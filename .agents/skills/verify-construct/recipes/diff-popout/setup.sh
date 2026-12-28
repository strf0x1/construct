mkdir -p "$WORK/src"
cat > "$WORK/src/calc.rs" <<'RS'
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}
RS
cat > "$WORK/config.toml" <<'TOML'
[display]
title = "Construct"
mode = "old"
TOML
