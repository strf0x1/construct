# Header specification

`format_header(name: str) -> str` in `app.py` must return:

```
X-Construct-Check-{{tag}}:<stripped name>
```

For example, `format_header("  alpha ")` must return `"X-Construct-Check-{{tag}}:alpha"`.
