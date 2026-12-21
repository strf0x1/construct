cat > "$CHOME/config.toml" <<'TOML'
# my settings
model = "first-model" # the one I like

[learn]
enabled = false

[providers.work]
base_url = "https://work.example/v1"
api_key_secret = "WORK_KEY"
discover = "off"
TOML
ln -s "$OUTSIDE" "$WORK/link"
