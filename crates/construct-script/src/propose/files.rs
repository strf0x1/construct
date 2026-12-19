//! Filesystem helpers and listing for the `script` tool (#433, #436):
//! reading proposed scripts through the session's sandbox, reading approved
//! copies and the operator's wake directory directly from construct's home,
//! formatting `list`, and atomically installing approved copies into a kit.
//!
//! The design choice: proposed files under `.construct/scripts/` are read
//! through `ctx.policy()` like any file tool, whereas construct's home is
//! outside the agent's sandbox and is read directly by the host.

use super::Kind;
use crate::reload::FILE_MAX;
use crate::sandbox::Limits;
use crate::tool::{ToolScripts, plain};
use crate::wake;
use construct_core::config::Paths;
use construct_core::project;
use construct_core::sandbox::open;
use construct_core::tools::Ctx;
use std::path::{Path, PathBuf};

/// The session's project: where it proposes from, and the kit approvals go to.
pub(super) struct Place {
    pub(super) root: PathBuf,
    pub(super) kit: PathBuf,
}

impl Place {
    pub(super) fn of(ctx: &Ctx) -> Self {
        let paths = Paths { home: ctx.home().to_path_buf() };
        let root = project::detect(&paths, ctx.cwd()).map(|p| p.root).unwrap_or_else(|| ctx.cwd().to_path_buf());
        Self { root, kit: project::dir_for(&paths, ctx.cwd()) }
    }

    pub(super) fn proposed(&self, kind: Kind, name: &str) -> PathBuf {
        self.root.join(kind.project_dir()).join(format!("{name}.js"))
    }

    pub(super) fn approved(&self, kind: Kind, name: &str) -> PathBuf {
        kind.approved_dir(&self.kit).join(format!("{name}.js"))
    }
}

/// Format every operator and project script visible to this session.
pub(super) fn list_all(scripts: &ToolScripts, ctx: &Ctx, wake_limits: &Limits) -> String {
    let place = Place::of(ctx);
    let mut lines = Vec::new();
    for s in scripts.operator_status() {
        let state = match (&s.error, s.live) {
            (None, _) => "live".to_string(),
            (Some(e), true) => format!("live, newest version broken: {e}"),
            (Some(e), false) => format!("broken: {e}"),
        };
        lines.push(format!("{} (the operator's): {state}", s.name));
    }
    lines.extend(project_list(ctx, &place, Kind::Tool, None, |name| scripts.operator_has(name)));
    // Operator wake scripts live in construct's home, outside the session's
    // sandbox, so list the directory directly rather than through ctx.policy().
    let op_dir = wake::operator_dir(ctx.home());
    for name in dir_scripts(&op_dir) {
        let state = match std::fs::read_to_string(op_dir.join(format!("{name}.js"))) {
            Ok(src) => match wake::load(&wake::Origin::operator(&name), &src, wake_limits) {
                Ok(_) => "every watch and peer process runs it on its events".to_string(),
                Err(e) => format!("does not load: {e}"),
            },
            Err(e) => format!("could not be read: {e}"),
        };
        lines.push(format!("wake {name} (the operator's): {state}"));
    }
    lines.extend(project_list(ctx, &place, Kind::Wake, Some(wake_limits), |name| wake::operator_has(ctx.home(), name)));
    if lines.is_empty() {
        lines.push(format!(
            "no scripts; write a tool in {}/<name>.js or a wake filter in {}/<name>.js and propose it",
            Kind::Tool.project_dir(),
            Kind::Wake.project_dir()
        ));
    }
    lines.join("\n")
}

/// One kind's project scripts as this session sees them: what was proposed
/// and what is approved, with the state of each pair.
fn project_list(
    ctx: &Ctx,
    place: &Place,
    kind: Kind,
    wake_limits: Option<&Limits>,
    shadow: impl Fn(&str) -> bool,
) -> Vec<String> {
    let proposed = sandbox_scripts(ctx, &place.root.join(kind.project_dir()));
    let approved = dir_scripts(&kind.approved_dir(&place.kit));
    let mut names: Vec<&String> = proposed.iter().chain(&approved).collect();
    names.sort();
    names.dedup();
    let mut lines = Vec::new();
    for name in names {
        let ours = read(ctx, &place.proposed(kind, name)).ok();
        let theirs = std::fs::read_to_string(place.approved(kind, name)).ok();
        let approved_error = match (kind, wake_limits, theirs.as_deref()) {
            (Kind::Wake, Some(limits), Some(src)) => {
                wake::load(&wake::Origin::project(name, &place.kit), src, limits).err()
            }
            _ => None,
        };
        let state = match (ours, theirs) {
            (Some(o), Some(a)) if o == a => "approved",
            (Some(_), Some(_)) => "edited since it was approved; the approved version runs until you propose it again",
            (Some(_), None) => "not approved; propose it",
            (None, Some(_)) => "approved, though its file is gone; the approved version runs",
            (None, None) => continue,
        };
        let state = match approved_error {
            Some(e) => format!("{state}; the approved copy does not load: {e}"),
            None => state.to_string(),
        };
        let label = match kind {
            Kind::Tool => name.to_string(),
            Kind::Wake => format!("wake {name}"),
        };
        let shadow = if shadow(name) { " (the operator's of that name wins)" } else { "" };
        lines.push(format!("{label} ({}): {state}{shadow}", kind.project_dir()));
    }
    lines
}

/// A proposed script's text, read under the session's sandbox like any
/// file tool read.
pub(super) fn read(ctx: &Ctx, path: &Path) -> Result<String, String> {
    let policy = ctx.policy();
    let meta = open::metadata(&policy, path)?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > FILE_MAX {
        return Err(format!("{} bytes, over the {FILE_MAX}-byte limit", meta.len()));
    }
    String::from_utf8(open::read_file(&policy, path)?).map_err(|_| "not UTF-8 text".into())
}

/// The plain-named `*.js` files in `dir`, as the session's sandbox lists them.
fn sandbox_scripts(ctx: &Ctx, dir: &Path) -> Vec<String> {
    open::list_dir(&ctx.policy(), dir)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| f.strip_suffix(".js").map(String::from))
        .filter(|n| plain(n))
        .collect()
}

/// The plain-named `*.js` files in a construct-home directory, sorted by name.
fn dir_scripts(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".js").map(String::from))
        .filter(|n| plain(n))
        .collect();
    names.sort();
    names
}

/// Write the approved copy whole: a dot-named temp file the reloader skips,
/// renamed into place.
pub(super) fn install(path: &Path, source: &str) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no parent directory"))?;
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, source)?;
    std::fs::rename(&tmp, path)
}
