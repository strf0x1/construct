cat > "$WORK/config.toml" <<'TOML'
[display]
title = "Construct"
layout = "compact"
accent = "orange"
show_lines = true
tab_width = 2
wrap = true

[limits]
rows = 250
TOML
cat > "$WORK/view.rs" <<'RS'
use crate::theme;

pub fn label(path: &str) -> String {
    let name = path.trim();
    if name.is_empty() {
        return String::new();
    }
    format!("Edit {}", name)
}
RS
