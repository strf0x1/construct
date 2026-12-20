//! splash-lab: construct's splash, mocked with the same libraries (ratatui
//! 0.30, tachyonfx 0.25, crossterm 0.29), for trying intro logos, motion and
//! taglines side by side.
//!
//!   cargo run --release                 interactive (keys on screen)
//!   cargo run --release -- shot ...     render frames to PNG (see `usage`)

mod cut;
mod font;
mod fx;
mod pixels;
mod splash;
mod svg;
mod taglines;
mod theme;
mod variants;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::{execute, terminal};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use splash::{Part, Placed};
use std::io::Write;
use std::time::Instant;
use tachyonfx::{Duration, Effect, EffectRenderer};
use variants::{ALL, TagFx};

struct Lab {
    variant: usize,
    take: usize,
    tag: usize,
    tag_fx: Option<TagFx>,
    motion: bool,
    label: bool,
    seed: u64,
    fx: Vec<(Part, Effect)>,
    /// Queue the whole intro (or only the tagline's) on the next frame.
    pending: Option<bool>,
    size: (u16, u16),
    /// The title, or the whole splash, cut away until the next replay.
    gone: Option<Part>,
    /// Queue the exit (the splash leaving as a first turn starts).
    exit: bool,
}

impl Lab {
    fn new() -> Self {
        Self {
            variant: 1,
            take: 0,
            tag: 0,
            tag_fx: None,
            motion: true,
            label: true,
            seed: 7,
            fx: vec![],
            pending: Some(true),
            size: (0, 0),
            gone: None,
            exit: false,
        }
    }

    fn tag_fx(&self) -> TagFx {
        self.tag_fx.unwrap_or(ALL[self.variant].tag)
    }

    fn replay(&mut self) {
        self.fx.clear();
        self.gone = None;
        self.pending = Some(true);
    }

    fn running(&self) -> bool {
        !self.fx.is_empty() || self.pending.is_some() || self.exit
    }

    /// Draw one frame into `buf`, advancing the effects by `dt`.
    fn render(&mut self, buf: &mut Buffer, dt: Duration) {
        let area = buf.area;
        if (area.width, area.height) != self.size {
            self.size = (area.width, area.height);
            self.replay();
        }
        let v = &ALL[self.variant];
        let main = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(4));
        let title = (v.title)(main.width);
        let tagline = taglines::LINES[self.tag].1;
        let rects = splash::draw(buf, main, &title, tagline);
        splash::chrome(buf, area);
        let placed = Placed { rects, tag: self.tag_fx(), seed: self.seed };
        let blank = |buf: &mut Buffer, r: Rect| {
            for y in r.y..r.bottom() {
                for x in r.x..r.right() {
                    buf[(x, y)].set_symbol(" ");
                }
            }
        };
        match self.gone {
            Some(Part::ClearAll) => blank(buf, main),
            Some(_) => blank(buf, placed.get(Part::Title)),
            None => {}
        }
        match self.pending.take() {
            Some(_) if !self.motion => self.fx.clear(),
            Some(true) => self.fx = (v.intro)(self.take.min(v.takes.len() - 1), &placed),
            Some(false) => {
                self.fx.retain(|(p, _)| !matches!(p, Part::Tagline | Part::Mark));
                self.fx.extend(splash::tagline_fx(&placed, 0));
            }
            None => {}
        }
        if std::mem::take(&mut self.exit) && self.gone.is_none() {
            self.fx = exit_fx(&placed);
        }
        for (part, e) in &mut self.fx {
            let r = placed.get(*part).intersection(area);
            if !r.is_empty() {
                buf.render_effect(e, r, dt);
            } else {
                e.process(dt, &mut Buffer::empty(Rect::new(0, 0, 1, 1)), Rect::new(0, 0, 1, 1));
            }
        }
        for (part, e) in &self.fx {
            if !e.running() && matches!(part, Part::ClearTitle | Part::ClearAll) && self.gone != Some(Part::ClearAll) {
                self.gone = Some(*part);
            }
        }
        if self.gone.is_some() {
            let fresh = std::mem::take(&mut self.fx);
            self.fx = fresh.into_iter().filter(|(p, _)| !matches!(p, Part::Title)).collect();
        }
        self.fx.retain(|(_, e)| e.running());
        if self.label {
            self.draw_label(buf, area);
        }
    }

    fn draw_label(&self, buf: &mut Buffer, area: Rect) {
        let v = &ALL[self.variant];
        let (kind, _) = taglines::LINES[self.tag];
        let faint = Style::new().fg(theme::FAINT);
        let on = Style::new().fg(theme::SOFT);
        let parts: Vec<(String, Style)> = vec![
            (" splash lab  ".into(), Style::new().fg(theme::ACCENT2).add_modifier(Modifier::BOLD)),
            (format!("logo {}/{} ", self.variant + 1, ALL.len()), faint),
            (v.name.into(), on),
            ("  motion ".into(), faint),
            (if self.motion { v.takes[self.take.min(v.takes.len() - 1)] } else { "off" }.into(), on),
            ("  tagline ".into(), faint),
            (format!("{}/{} {}", self.tag + 1, taglines::LINES.len(), kind.label()), on),
            (" · ".into(), faint),
            (self.tag_fx().label().into(), on),
        ];
        let mut x = area.x;
        for (s, st) in parts {
            buf.set_string(x, area.y, &s, st);
            x += s.chars().count() as u16;
        }
        let keys = " ←→ logo  ↑↓ motion  s shuffle  t/T tagline  g roll  a treatment  x exit  r replay  m motion  i hide  q quit ";
        buf.set_string(area.x, area.y + 1, keys, faint);
    }

    /// A key; false to quit.
    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        let n = ALL.len();
        let takes = ALL[self.variant].takes.len();
        let lines = taglines::LINES.len();
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return false,
            KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => return false,
            KeyCode::Right | KeyCode::Char('l') => (self.variant, self.take) = ((self.variant + 1) % n, 0),
            KeyCode::Left | KeyCode::Char('h') => (self.variant, self.take) = ((self.variant + n - 1) % n, 0),
            KeyCode::Down | KeyCode::Char('j') => self.take = (self.take + 1) % takes,
            KeyCode::Up | KeyCode::Char('k') => self.take = (self.take + takes - 1) % takes,
            KeyCode::Char(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                if i < n {
                    (self.variant, self.take) = (i, 0);
                }
            }
            KeyCode::Char('t') => {
                self.tag = (self.tag + 1) % lines;
                self.pending = Some(false);
                return true;
            }
            KeyCode::Char('T') => {
                self.tag = (self.tag + lines - 1) % lines;
                self.pending = Some(false);
                return true;
            }
            KeyCode::Char('g') => {
                self.seed = self.seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                let mut r = pixels::Rng::new(self.seed);
                self.tag = taglines::roll(r.next(), r.next());
                self.pending = Some(false);
                return true;
            }
            KeyCode::Char('a') => {
                self.tag_fx = Some(self.tag_fx().next());
                self.pending = Some(false);
                return true;
            }
            KeyCode::Char('m') => self.motion = !self.motion,
            KeyCode::Char('x') => {
                self.exit = true;
                return true;
            }
            KeyCode::Char('s') => {
                // a fresh launch with the logo rotating: any logo, any take, a rolled line
                self.seed = self.seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                let mut r = pixels::Rng::new(self.seed);
                self.variant = 1 + (r.next() * (n - 1) as f32) as usize % (n - 1);
                self.take = (r.next() * ALL[self.variant].takes.len() as f32) as usize;
                self.tag = taglines::roll(r.next(), r.next());
            }
            KeyCode::Char('i') | KeyCode::Char('?') => {
                self.label = !self.label;
                return true;
            }
            KeyCode::Char('r') | KeyCode::Char(' ') | KeyCode::Enter => {}
            _ => return true,
        }
        self.replay();
        true
    }
}

/// The splash leaving as the first turn starts: the logo is cut and its
/// halves flicker out, then the rest drops away.
fn exit_fx(p: &Placed) -> Vec<(Part, Effect)> {
    use tachyonfx::fx;
    vec![
        (Part::Halo, cut::slice(1000, splash::offset(p, Part::Halo), p.seed)),
        (Part::Tagline, fx::prolong_start(250, cut::vanish(420))),
        (Part::Rule, fx::prolong_start(300, cut::vanish(380))),
        (Part::Rows, fx::prolong_start(340, cut::vanish(420))),
        (Part::Hints, fx::prolong_start(380, cut::vanish(420))),
        (Part::ClearAll, fx::sleep(1000)),
    ]
}

fn interactive() -> std::io::Result<()> {
    let mut out = std::io::stdout();
    terminal::enable_raw_mode()?;
    execute!(out, terminal::EnterAlternateScreen, crossterm::cursor::Hide)?;
    let backend = ratatui::backend::CrosstermBackend::new(std::io::stdout());
    let mut term = ratatui::Terminal::new(backend)?;
    let mut lab = Lab::new();
    let mut last = Instant::now();
    let mut dirty = true;
    let result = (|| -> std::io::Result<()> {
        loop {
            if dirty || lab.running() {
                let now = Instant::now();
                let dt = Duration::from_millis(now.duration_since(last).as_millis().min(100) as u32);
                last = now;
                execute!(std::io::stdout(), terminal::BeginSynchronizedUpdate)?;
                term.draw(|f| {
                    let area = f.area();
                    lab.render(f.buffer_mut(), dt);
                    let _ = area;
                })?;
                execute!(std::io::stdout(), terminal::EndSynchronizedUpdate)?;
                dirty = false;
            }
            let wait = if lab.running() { 12 } else { 500 };
            if event::poll(std::time::Duration::from_millis(wait))? {
                match event::read()? {
                    Event::Key(k) if k.kind != KeyEventKind::Release => {
                        if !lab.key(k.code, k.modifiers) {
                            return Ok(());
                        }
                        last = Instant::now();
                        dirty = true;
                    }
                    Event::Resize(..) => dirty = true,
                    _ => {}
                }
            } else if !lab.running() {
                last = Instant::now();
            }
        }
    })();
    execute!(out, crossterm::cursor::Show, terminal::LeaveAlternateScreen)?;
    terminal::disable_raw_mode()?;
    out.flush()?;
    result
}

fn usage() -> ! {
    eprintln!(
        "usage: splash-lab [shot --variant N|name --take N --tag N --tagfx beam|type|decode \
         --cols C --rows R --at ms,ms,... --out file.png [--strip] [--no-motion]]"
    );
    std::process::exit(2)
}

fn shot(args: &[String]) -> std::io::Result<()> {
    let mut lab = Lab::new();
    lab.label = false;
    let (mut cols, mut rows) = (100u16, 32u16);
    let mut at: Vec<u32> = vec![3000];
    let mut out = String::from("/tmp/splash.png");
    let mut strip = false;
    let mut tall = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().unwrap_or_else(|| usage());
        match a.as_str() {
            "--variant" => {
                let v = val();
                lab.variant = v.parse::<usize>().map(|n| n - 1).unwrap_or_else(|_| {
                    ALL.iter().position(|x| x.name == v).unwrap_or_else(|| usage())
                });
            }
            "--take" => lab.take = val().parse().unwrap_or_else(|_| usage()),
            "--tag" => lab.tag = val().parse::<usize>().unwrap_or_else(|_| usage()).saturating_sub(1),
            "--tagfx" => {
                lab.tag_fx = Some(match val().as_str() {
                    "type" => TagFx::Type,
                    "decode" => TagFx::Decode,
                    _ => TagFx::Beam,
                })
            }
            "--cols" => cols = val().parse().unwrap_or_else(|_| usage()),
            "--rows" => rows = val().parse().unwrap_or_else(|_| usage()),
            "--at" => at = val().split(',').filter_map(|s| s.trim().parse().ok()).collect(),
            "--out" => out = val(),
            "--strip" => strip = true,
            "--no-motion" => lab.motion = false,
            "--exit" => lab.exit = true,
            "--tall" => tall = true,
            _ => usage(),
        }
    }
    let area = Rect::new(0, 0, cols, rows);
    let mut frames = Vec::new();
    let mut t = 0u32;
    let mut halo = Rect::ZERO;
    let mut word_rows = (0, 0);
    for &stop in &at {
        let mut buf = Buffer::empty(area);
        lab.render(&mut buf, Duration::from_millis(0));
        while t + 16 <= stop {
            buf = Buffer::empty(area);
            lab.render(&mut buf, Duration::from_millis(16));
            t += 16;
        }
        buf = Buffer::empty(area);
        lab.render(&mut buf, Duration::from_millis(stop - t));
        t = stop;
        if halo.is_empty() {
            let title = (ALL[lab.variant].title)(cols);
            let main = Rect::new(0, 0, cols, rows - 4);
            let rects = splash::draw(&mut Buffer::empty(area), main, &title, taglines::LINES[lab.tag].1);
            let p = Placed { rects, tag: lab.tag_fx(), seed: 0 };
            halo = p.get(Part::Halo);
            word_rows = (if tall { p.get(Part::Sky).y } else { halo.y + 1 }, p.get(Part::Rule).bottom());
        }
        frames.push((format!("{} · {} · {stop} ms", ALL[lab.variant].name, ALL[lab.variant].takes[lab.take]), buf));
    }
    let svg_text = if strip {
        svg::strip(&frames, word_rows, (halo.x, halo.right()))
    } else {
        svg::frame(&frames[frames.len() - 1].1)
    };
    let svg_path = format!("{out}.svg");
    std::fs::write(&svg_path, svg_text)?;
    let ok = std::process::Command::new("rsvg-convert").args(["-o", &out, &svg_path]).status()?.success();
    if ok {
        let _ = std::fs::remove_file(&svg_path);
        println!("{out}");
    } else {
        println!("{svg_path}");
    }
    Ok(())
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => interactive(),
        Some("shot") => shot(&args[1..]),
        _ => usage(),
    }
}
