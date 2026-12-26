//! Bounded SFTP operations. All traversal and patch parsing stays client-side.
use super::*;
use anyhow::ensure;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn number(a: &Value, k: &str, default: u64) -> u64 {
    a[k].as_u64().unwrap_or(default)
}
async fn load(s: &SftpSession, path: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    s.open(path)
        .await?
        .take(MAX_BUILTIN_EDITOR_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(
        bytes.len() <= MAX_BUILTIN_EDITOR_BYTES,
        "file exceeds 512 KiB"
    );
    Ok(bytes)
}
fn decode(bytes: &[u8]) -> Result<(String, &'static encoding_rs::Encoding)> {
    ensure!(!has_control_bytes(bytes), "binary file");
    let enc = if std::str::from_utf8(bytes).is_ok() {
        encoding_rs::UTF_8
    } else {
        encoding_rs::GBK
    };
    let text = enc
        .decode_without_bom_handling_and_without_replacement(bytes)
        .context("invalid UTF-8 or GBK")?;
    ensure!(
        enc.encode(&text).0.as_ref() == bytes,
        "lossy text conversion"
    );
    Ok((text.into_owned(), enc))
}

async fn search(s: &SftpSession, path: &str, a: &Value, content: bool) -> Result<Value> {
    let pattern = glob::Pattern::new(a["pattern"].as_str().unwrap_or("*"))?;
    let limit = number(a, "limit", 100).clamp(1, 500) as usize;
    let depth = number(a, "max_depth", 4).min(16);
    let query = a["query"].as_str().unwrap_or_default();
    let mut queue = std::collections::VecDeque::from([(path.to_owned(), 0)]);
    let mut matches = Vec::new();
    let (mut visited, mut scanned, mut skipped, mut truncated) = (0, 0, 0, false);
    'tree: while let Some((dir, level)) = queue.pop_front() {
        let entries = match list_dir_impl(s, &dir).await {
            Ok(v) => v,
            Err(e) if level == 0 => return Err(e),
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        for e in entries {
            visited += 1;
            if visited > 10000 || matches.len() >= limit {
                truncated = true;
                break 'tree;
            }
            if e.name.contains(['/', '\\']) || e.full_path.len() > 4096 {
                skipped += 1;
                continue;
            }
            if e.is_dir && level < depth {
                queue.push_back((e.full_path.clone(), level + 1));
            }
            if !pattern.matches(&e.name) {
                continue;
            }
            if !content {
                matches.push(json!({"path":e.full_path,"size":e.size,"is_directory":e.is_dir}));
                continue;
            }
            if e.permissions_mode & 0o170000 != 0o100000 || e.size > MAX_BUILTIN_EDITOR_BYTES as u64
            {
                skipped += 1;
                continue;
            }
            scanned += 1;
            if scanned > 256 {
                truncated = true;
                break 'tree;
            }
            let Ok((text, _)) = load(s, &e.full_path).await.and_then(|bytes| decode(&bytes)) else {
                skipped += 1;
                continue;
            };
            for (n, line) in text.lines().enumerate() {
                if let Some(i) = line.find(query) {
                    if matches.len() == limit {
                        truncated = true;
                        break 'tree;
                    }
                    let start = line[..i].char_indices().rev().nth(79).map_or(0, |(i, _)| i);
                    matches.push(json!({"path":e.full_path,"line":n+1,"text":line[start..].chars().take(400).collect::<String>()}));
                }
            }
        }
    }
    Ok(json!({"matches":matches,"truncated":truncated,"skipped":skipped,"visited":visited}))
}

// Single-file unified hunks only. Reject fuzz, malformed counts and overlapping hunks.
fn patch(original: &str, input: &str) -> Result<String> {
    let header = regex::Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@.*$")?;
    let mut lines = input.lines().peekable();
    if lines.peek().is_some_and(|l| l.starts_with("--- ")) {
        ensure!(
            lines.next() != Some("--- /dev/null")
                && lines
                    .next()
                    .is_some_and(|l| l.starts_with("+++ ") && l != "+++ /dev/null"),
            "invalid patch paths"
        );
    }
    let src: Vec<_> = original.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut hunks = 0;
    let mut newline = original.ends_with('\n');
    while let Some(h) = lines.next() {
        let c = header.captures(h).context("invalid unified diff header")?;
        let n = |k| -> Result<usize> { Ok(c.get(k).map_or("1", |v| v.as_str()).parse()?) };
        let (old, new) = (n(2)?, n(4)?);
        let start = n(1)?
            .checked_sub(usize::from(old > 0))
            .context("invalid old line")?;
        ensure!(
            start >= i && start <= src.len(),
            "conflict: hunk outside file"
        );
        out.extend_from_slice(&src[i..start]);
        i = start;
        ensure!(
            Some(n(3)?) == out.len().checked_add(usize::from(new > 0)),
            "conflict: invalid new line"
        );
        let base = out.len();
        while i - start < old || out.len() - base < new {
            let l = lines.next().context("incomplete patch")?;
            let prefix = *l.as_bytes().first().context("missing patch prefix")?;
            ensure!(matches!(prefix, b' ' | b'-' | b'+'), "invalid patch prefix");
            let value = &l[1..];
            let no_newline = lines.next_if_eq(&"\\ No newline at end of file").is_some();
            if prefix != b'+' {
                ensure!(src.get(i) == Some(&value), "conflict at line {}", i + 1);
                i += 1;
                if no_newline {
                    ensure!(
                        i == src.len() && !original.ends_with('\n'),
                        "conflict: newline"
                    );
                }
            }
            if prefix != b'-' {
                out.push(value);
                if i == src.len() {
                    newline = !no_newline;
                }
            }
        }
        ensure!(
            i - start == old && out.len() - base == new,
            "invalid hunk counts"
        );
        hunks += 1;
    }
    ensure!(hunks > 0, "missing patch hunks");
    out.extend_from_slice(&src[i..]);
    let sep = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    ensure!(
        !original.contains("\r\n") || !original.replace("\r\n", "").contains('\n'),
        "mixed line endings"
    );
    let mut result = out.join(sep);
    if !out.is_empty() && newline {
        result.push_str(sep);
    }
    Ok(result)
}

fn preview(before: &str, after: &str) -> String {
    let a: Vec<_> = before.split_inclusive('\n').collect();
    let b: Vec<_> = after.split_inclusive('\n').collect();
    let first = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[first..]
        .iter()
        .rev()
        .zip(b[first..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let mut diff = String::new();
    let ranges = [
        ("-", &a[first..a.len() - end]),
        ("+", &b[first..b.len() - end]),
    ];
    if before != after {
        let old = ranges[0].1.len();
        let new = ranges[1].1.len();
        diff = format!(
            "@@ -{},{old} +{},{new} @@\n",
            first + usize::from(old > 0),
            first + usize::from(new > 0)
        );
    }
    for (p, lines) in ranges {
        for l in lines.iter() {
            diff.push_str(p);
            diff.push_str(l);
            if !l.ends_with('\n') {
                diff.push_str("\n\\ No newline at end of file\n");
            }
        }
    }
    diff
}

fn change(old: &str, a: &Value, is_patch: bool) -> Result<String> {
    if is_patch {
        return patch(old, a["patch"].as_str().context("missing patch")?);
    }
    let from = a["old_text"].as_str().context("missing old_text")?;
    let to = a["new_text"].as_str().context("missing new_text")?;
    ensure!(!from.is_empty(), "old_text must be nonempty");
    let count = old.matches(from).count();
    ensure!(
        count > 0 && count as u64 == number(a, "expected_matches", 1),
        "conflict: found {count} matches"
    );
    ensure!(
        count.saturating_mul(to.len()) <= 1024 * 1024,
        "replacement too large"
    );
    Ok(old.replace(from, to))
}

pub(super) async fn run(s: &SftpSession, op: &str, a: &Value) -> Result<Value> {
    let path = a["path"].as_str().context("missing path")?;
    if op.starts_with("search_") {
        return search(s, path, a, op == "search_remote_content").await;
    }
    let raw = load(s, path).await?;
    let (text, enc) = decode(&raw)?;
    let hash = digest(&raw);
    if op == "read_remote_text_file" {
        let start = number(a, "start_line", 1);
        let end = number(a, "end_line", u64::MAX);
        ensure!(start >= 1 && end >= start, "invalid line range");
        ensure!(
            text.lines().count() <= MAX_BUILTIN_EDITOR_LINES
                && text
                    .lines()
                    .all(|l| l.len() <= MAX_BUILTIN_EDITOR_LINE_BYTES),
            "file exceeds editor limits, use byte windows"
        );
        let mut content = String::new();
        for (i, line) in text.split_inclusive('\n').enumerate() {
            let n = i as u64 + 1;
            if (start..=end).contains(&n) {
                if a["line_numbers"] == true {
                    content.push_str(&format!("{n}\t"));
                }
                content.push_str(line);
            }
        }
        return Ok(
            json!({"path":path,"encoding":enc.name(),"sha256":hash,"content":content,"total_lines":text.lines().count()}),
        );
    }
    if let Some(expected) = a["expected_sha256"].as_str() {
        ensure!(expected == hash, "conflict: file hash changed");
    }
    let after = change(&text, a, op == "apply_remote_patch")?;
    let (bytes, _, loss) = enc.encode(&after);
    ensure!(
        !loss && bytes.len() <= 1024 * 1024 && !has_control_bytes(&bytes),
        "invalid or oversized replacement for {}",
        enc.name()
    );
    let dry = a["dry_run"] == true;
    let mut result = json!({"path":path,"encoding":enc.name(),"changed":text!=after,"dry_run":dry,"original_sha256":hash,"sha256":digest(&bytes),"diff":preview(&text,&after)});
    if !dry && text != after {
        let meta = s.symlink_metadata(path).await?;
        ensure!(
            meta.permissions.unwrap_or(0) & 0o170000 == 0o100000,
            "edit requires a regular file"
        );
        let tmp = format!("{path}.ms-{}", Uuid::new_v4());
        let backup = a["backup"].as_bool().unwrap_or(true);
        let saved = if backup {
            format!("{path}.bak")
        } else {
            format!("{tmp}.original")
        };
        let mut f = s
            .open_with_flags_and_attributes(
                &tmp,
                OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE,
                chmod_attributes(0o600),
            )
            .await?;
        let apply = async {
            s.set_metadata(
                &tmp,
                chmod_attributes(meta.permissions.unwrap_or(0) & 0o777),
            )
            .await?;
            f.write_all(&bytes).await?;
            f.shutdown().await?;
            ensure!(
                load(s, path).await? == raw,
                "conflict: file changed before write"
            );
            ensure!(
                s.symlink_metadata(&saved).await.is_err(),
                "conflict: backup already exists at {saved}"
            );
            s.rename(path, &saved).await?;
            if let Err(e) = s.rename(&tmp, path).await {
                s.rename(&saved, path)
                    .await
                    .with_context(|| format!("restore failed, original saved at {saved}"))?;
                return Err(e.into());
            }
            if backup {
                result["backup"] = json!(saved);
            } else if s.remove_file(&saved).await.is_err() {
                result["cleanup_required"] = json!(saved);
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(e) = apply {
            let _ = s.remove_file(&tmp).await;
            return Err(e);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_patch() {
        let diff = "--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n a\n-b\n+c\n";
        assert_eq!(patch("a\r\nb\r\n", diff).unwrap(), "a\r\nc\r\n");
        assert!(patch("a\nd\n", diff).is_err());
        assert!(patch("a\nb\n", &format!("{diff}--- a/g\n+++ b/g\n")).is_err());
        for (x, y) in [
            ("a\nb\n", "a\nc\n"),
            ("", "x\n"),
            ("a", "b"),
            ("a\n", ""),
            ("a\nb\n", "a\n"),
        ] {
            assert_eq!(patch(x, &preview(x, y)).unwrap(), y);
        }
    }
    #[test]
    fn exact() {
        let mut a = json!({"old_text":"x","new_text":"y"});
        assert!(change("xx", &a, false).is_err());
        a["expected_matches"] = json!(2);
        assert_eq!(change("xx", &a, false).unwrap(), "yy");
        assert_eq!(decode(b"\xd6\xd0\xce\xc4").unwrap().0, "中文");
        assert!(decode(b"x\0").is_err());
    }
}
