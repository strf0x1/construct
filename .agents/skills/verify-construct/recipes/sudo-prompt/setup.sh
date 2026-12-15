#!/usr/bin/env bash
set -euo pipefail
cat >"$CHOME/config.toml" <<'EOF'
[learn]
enabled = false
[github]
mode = "off"
EOF

cat >"$OUTSIDE/fake-sudo" <<EOF
#!/bin/sh
has_s=no
has_k=no
prompt=""
target_user="root"
while [ \$# -gt 0 ]; do
    case "\$1" in
        -S) has_s=yes; shift ;;
        -k) has_k=yes; shift ;;
        -p) prompt="\$2"; shift 2 ;;
        -u) target_user="\$2"; shift 2 ;;
        -g) shift 2 ;;
        -H|-E|-P) shift ;;
        --) shift; break ;;
        *) break ;;
    esac
done
printf '%s' "\$prompt" >&2
IFS= read -r pw
if [ "\$pw" != "pw42" ]; then
    printf 'AUTH=fail HAS_S=%s HAS_K=%s USER=%s\n' "\$has_s" "\$has_k" "\$target_user" >> "$OUTSIDE/sudo.log"
    printf 'Sorry, try again.\n%ssudo: 1 incorrect password attempt\n' "\$prompt" >&2
    exit 1
fi
printf 'AUTH=ok HAS_S=%s HAS_K=%s USER=%s\n' "\$has_s" "\$has_k" "\$target_user" >> "$OUTSIDE/sudo.log"
printf 'sudo-verified user=%s echoed=%s\n' "\$target_user" "\$pw"
EOF
chmod +x "$OUTSIDE/fake-sudo"
