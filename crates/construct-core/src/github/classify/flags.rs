//! `gh` flag scanning: positional extraction, `-R`/`--repo`, `--fill`, and
//! local file-reading flags (`--body-file`, `--input`, `-F k=@file`, `release upload`).

use super::{FileArg, normalize_repo};

pub(super) struct ScannedFlags {
    pub explicit_repo: Option<String>,
    pub has_fill: bool,
    pub reads_stdin: bool,
    pub file_args: Vec<FileArg>,
}

pub(super) fn collect_positionals(argv: &[String]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        if a == "--" {
            for (j, item) in argv.iter().enumerate().skip(i + 1) {
                out.push((j, item.clone()));
            }
            break;
        }
        if a.starts_with('-') {
            i += if flag_takes_value(a) { 2 } else { 1 };
            continue;
        }
        out.push((i, a.to_string()));
        i += 1;
    }
    out
}

fn flag_takes_value(flag: &str) -> bool {
    const VALUE_FLAGS: &str = "-R --repo -X --method -f -F --raw-field --field --input -H --header -q --jq -t --template --body -b --body-file --title --base -B --head --limit -L --state -s --label -l --assignee -a --author -A --json --hostname --comment -c --milestone -m --project -p --reviewer -r --search -S --workflow -w --branch --commit --event --job -j";
    VALUE_FLAGS.split(' ').any(|f| f == flag)
}

pub(super) fn scan_flags(
    argv: &[String],
    top: &str,
    sub: &str,
    positionals: &[(usize, String)],
    gh_repo: Option<&str>,
) -> ScannedFlags {
    let mut explicit_repo = gh_repo.and_then(normalize_repo);
    let mut file_args = Vec::new();
    let mut reads_stdin = false;
    let mut has_fill = false;

    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        if a == "--" {
            break;
        }
        if a == "-R" || a == "--repo" {
            if let Some(val) = argv.get(i + 1) {
                explicit_repo = normalize_repo(val).or(explicit_repo);
                i += 2;
                continue;
            }
        } else if let Some(val) = a.strip_prefix("--repo=").or_else(|| a.strip_prefix("-R=")) {
            explicit_repo = normalize_repo(val).or(explicit_repo);
        } else if matches!(a, "--fill" | "--fill-first" | "--fill-verbose" | "-f") && top == "pr" && sub == "create" {
            has_fill = true;
        } else if a == "--body-file" || (a == "-F" && top != "api") {
            if let Some(val) = argv.get(i + 1) {
                record_file(i + 1, "", val, &mut reads_stdin, &mut file_args);
                i += 2;
                continue;
            }
        } else if let Some(val) = a.strip_prefix("--body-file=") {
            record_file(i, "--body-file=", val, &mut reads_stdin, &mut file_args);
        } else if top == "api" && a == "--input" {
            if let Some(val) = argv.get(i + 1) {
                record_file(i + 1, "", val, &mut reads_stdin, &mut file_args);
                i += 2;
                continue;
            }
        } else if top == "api"
            && let Some(val) = a.strip_prefix("--input=")
        {
            record_file(i, "--input=", val, &mut reads_stdin, &mut file_args);
        } else if top == "api" && matches!(a, "-F" | "--field") {
            if let Some(val) = argv.get(i + 1) {
                if let Some((k, p)) = val.split_once("=@") {
                    record_file(i + 1, &format!("{k}=@"), p, &mut reads_stdin, &mut file_args);
                }
                i += 2;
                continue;
            }
        } else if top == "api"
            && let Some(val) = a.strip_prefix("--field=").or_else(|| a.strip_prefix("-F="))
            && let Some((k, p)) = val.split_once("=@")
        {
            let flag_prefix = if a.starts_with("--field=") { "--field=" } else { "-F=" };
            record_file(i, &format!("{flag_prefix}{k}=@"), p, &mut reads_stdin, &mut file_args);
        }
        i += 1;
    }

    if top == "release" && sub == "upload" {
        for (idx, path) in positionals.iter().skip(3) {
            let clean = path.split('#').next().unwrap_or(path);
            file_args.push(FileArg { arg_index: *idx, prefix: String::new(), path: clean.to_string() });
        }
    }

    ScannedFlags { explicit_repo, has_fill, reads_stdin, file_args }
}

fn record_file(arg_index: usize, prefix: &str, path: &str, reads_stdin: &mut bool, out: &mut Vec<FileArg>) {
    if path == "-" {
        *reads_stdin = true;
    } else {
        out.push(FileArg { arg_index, prefix: prefix.into(), path: path.into() });
    }
}
