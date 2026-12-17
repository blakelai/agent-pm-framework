//! Portable OKF bundles; raw attachments stay byte-identical, active records stay untouched.
use crate::{
    markdown::{Prose, heading_label},
    profile,
    records::{self, Records},
    sources,
    workspace::{Workspace, atomic_write, hash, parse_note},
};
use anyhow::{Context, Result, ensure};
use pulldown_cmark::{Event, LinkType, Tag};
use regex::Regex;
use serde_json::{Value, json};
use serde_yaml::{Mapping, Value as Yaml};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

// Applied only to definition spans recognized by the Markdown parser. Capture the
// destination inside its optional angle brackets, leaving the label and title intact.
static REFERENCE_DESTINATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A\[(?:\\[[:punct:]]|[^\\\]]|\\)*\]:",
        r"[ \t]*(?:\r?\n[ \t>]*)?",
        r"(?:<(?P<angle>(?:\\[[:punct:]]|[^\\>\r\n]|\\)*)>|(?P<bare>[^ \t\r\n]+))",
    ))
    .expect("valid reference destination pattern")
});

pub(crate) fn normalized(path: &Path) -> Result<PathBuf> {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                ensure!(result.pop(), "Path escapes filesystem root");
            }
            Component::CurDir => {}
            _ => result.push(part.as_os_str()),
        }
    }
    Ok(result)
}
fn destination(workspace: &Workspace, raw: &str) -> Result<PathBuf> {
    let path = sources::expanded(raw)?;
    let path = normalized(&if path.is_absolute() {
        path
    } else {
        workspace.root.join(path)
    })?;
    let mut existing = path.clone();
    let mut tail = vec![];
    while !existing.exists() {
        tail.push(
            existing
                .file_name()
                .context("Invalid export destination")?
                .to_owned(),
        );
        ensure!(existing.pop(), "Invalid export destination");
    }
    let mut output = existing.canonicalize()?;
    for component in tail.iter().rev() {
        output.push(component);
    }
    ensure!(
        !output.starts_with(&workspace.root) && !workspace.root.starts_with(&output),
        "Export to a separate directory outside the working Vault"
    );
    ensure!(
        !output.exists(),
        "Export destination exists; use a new directory to preserve history"
    );
    Ok(output)
}
pub(crate) fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"/._-~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
pub(crate) fn decode(text: &str) -> String {
    let mut out = vec![];
    let mut i = 0;
    let b = text.as_bytes();
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
        {
            let digit = |c: u8| (c as char).to_digit(16).unwrap() as u8;
            out.push(digit(b[i + 1]) * 16 + digit(b[i + 2]));
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
struct Links<'a> {
    workspace: &'a Workspace,
    records: Records,
    mapping: &'a BTreeMap<String, String>,
    legacy_fields: bool,
    nested_headings: BTreeMap<String, NestedHeadingAnchors>,
}

struct NestedHeadingAnchors {
    source_hash: String,
    by_reference: BTreeMap<String, String>,
    by_heading: BTreeMap<usize, String>,
}

impl NestedHeadingAnchors {
    fn plan(source: &str, prose: &Prose<'_>, requests: BTreeSet<String>) -> Self {
        let headings = prose.headings();
        let resolved: BTreeMap<_, _> = requests
            .into_iter()
            .filter_map(|reference| {
                let path: Vec<_> = reference.split('#').map(heading_label).collect();
                if path.iter().any(String::is_empty) {
                    return None;
                }
                let mut matches = headings
                    .iter()
                    .enumerate()
                    .filter(|(_, heading)| heading.path.ends_with(&path));
                let (index, _) = matches.next()?;
                matches.next().is_none().then_some((reference, index))
            })
            .collect();

        let mut used: BTreeSet<String> =
            prose.block_anchors().map(|(_, id)| id.to_owned()).collect();
        used.extend(
            headings
                .iter()
                .filter_map(|heading| heading.path.last())
                .map(|title| heading_slug(title)),
        );
        used.extend(html_anchor_ids(prose));
        let mut by_heading = BTreeMap::new();
        for index in resolved.values().copied().collect::<BTreeSet<_>>() {
            let slug = headings[index]
                .path
                .iter()
                .map(|title| heading_slug(title))
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("-");
            let base = format!("okf-heading-{slug}");
            let mut id = base.clone();
            let mut suffix = 2;
            while !used.insert(id.clone()) {
                id = format!("{base}-{suffix}");
                suffix += 1;
            }
            by_heading.insert(index, id);
        }
        let by_reference = resolved
            .into_iter()
            .map(|(reference, index)| (reference, by_heading[&index].clone()))
            .collect();
        Self {
            source_hash: hash(source.as_bytes()),
            by_reference,
            by_heading,
        }
    }
}

fn html_anchor_ids(prose: &Prose<'_>) -> Vec<String> {
    static ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\s(?:id|name)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap()
    });
    let mut ids = vec![];
    for event in prose.parser() {
        if let Event::Html(html) | Event::InlineHtml(html) = event {
            ids.extend(ID.captures_iter(&html).filter_map(|captures| {
                captures
                    .iter()
                    .skip(1)
                    .flatten()
                    .next()
                    .map(|id| id.as_str().to_owned())
            }));
        }
    }
    ids
}

fn reserved_body(path: &str) -> bool {
    matches!(
        Path::new(path).file_name().and_then(|name| name.to_str()),
        Some("index.md" | "log.md")
    )
}

fn note_body<'a>(path: &str, source: &'a str) -> Result<&'a str> {
    if reserved_body(path) {
        return Ok(source);
    }
    Ok(profile::frontmatter(source)?.1)
}

impl Links<'_> {
    fn plan_nested_headings(
        &self,
        concepts: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, NestedHeadingAnchors>> {
        // Plan before writing so forward and backward references use the same IDs.
        let mut requests = BTreeMap::<String, BTreeSet<String>>::new();
        for original in concepts.iter().filter(|path| path.as_str() != "index.md") {
            let source = profile::read_text(self.workspace, original)?;
            if !source.contains("[[") {
                continue;
            }
            let prose = Prose::new(note_body(original, &source)?);
            for (event, span) in prose.parser().into_offset_iter() {
                let Some((_, raw)) = prose.wiki_link(&event, span) else {
                    continue;
                };
                let (target, _) = records::split_wiki_alias(raw);
                if let Some((_, anchor)) = target.split_once('#')
                    && anchor.contains('#')
                    && !anchor.starts_with('^')
                    && let Ok(path) = self.records.resolve_body_link(original, raw)
                    && path != "index.md"
                    && concepts.contains(&path)
                {
                    requests.entry(path).or_default().insert(anchor.to_owned());
                }
            }
        }
        requests
            .into_iter()
            .map(|(path, anchors)| {
                let source = profile::read_text(self.workspace, &path)?;
                let prose = Prose::new(note_body(&path, &source)?);
                Ok((path, NestedHeadingAnchors::plan(&source, &prose, anchors)))
            })
            .collect()
    }

    fn lookup(&self, path: &Path) -> Option<(&String, &String)> {
        let relative = path.strip_prefix(&self.workspace.root).ok()?.to_str()?;
        self.mapping.get_key_value(relative)
    }

    fn target(&self, original: &str, target: &str, field: bool) -> Option<String> {
        let end = target.find(['?', '#']).unwrap_or(target.len());
        let (raw_file, suffix) = target.split_at(end);
        if raw_file.is_empty() || reqwest::Url::parse(target).is_ok() || target.starts_with("//") {
            return None;
        }
        let file = decode(raw_file);
        let root_relative = raw_file.starts_with('/');
        if !root_relative && file.starts_with('/') {
            return None;
        }
        let root = &self.workspace.root;
        let origin = root.join(original);
        let source = if root_relative {
            root.join(file.trim_start_matches('/'))
        } else {
            origin.parent()?.join(&file)
        };
        // An external path is not eligible for the v0.2 bundle-root fallback.
        let resolved = normalized(&source).ok()?;
        resolved.strip_prefix(root).ok()?;
        let direct = self.lookup(&resolved);
        let (relative, destination) = direct.or_else(|| {
            if field && self.legacy_fields && !root_relative {
                self.lookup(&normalized(&root.join(&file)).ok()?)
            } else {
                None
            }
        })?;
        if field
            && direct.is_some()
            && relative == destination
            && (root_relative || original == self.mapping[original])
            && !raw_file.contains(char::is_whitespace)
        {
            return None;
        }
        let origin = Path::new(&self.mapping[original]).parent().unwrap();
        let from = origin.components().collect::<Vec<_>>();
        let to = Path::new(destination).components().collect::<Vec<_>>();
        let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
        let mut path = PathBuf::new();
        for _ in common..from.len() {
            path.push("..");
        }
        for component in &to[common..] {
            path.push(component);
        }
        let suffix = if !field && suffix.starts_with("#^") {
            format!("#{}", &suffix[2..])
        } else {
            suffix.to_owned()
        };
        Some(format!("{}{}", encode(&path.to_string_lossy()), suffix))
    }

    fn href(&self, original: &str, target: &str) -> String {
        self.target(original, target, false)
            .unwrap_or_else(|| target.to_owned())
    }

    fn reference(&self, original: &str, definition: &str, dest: &str) -> Option<String> {
        let target = self.target(original, dest, false)?;
        let destination = REFERENCE_DESTINATION
            .captures(definition)
            .and_then(|caps| caps.name("angle").or_else(|| caps.name("bare")))?;
        let mut output = String::new();
        output.push_str(&definition[..destination.start()]);
        // The parser decodes Markdown escapes and entities in the URL.
        for ch in target.chars() {
            if matches!(ch, '\\' | '&' | '(' | ')' | '<' | '>') {
                output.push('\\');
            }
            output.push(ch);
        }
        output.push_str(&definition[destination.end()..]);
        Some(output)
    }

    fn field(&self, original: &str, value: Option<&mut Yaml>) -> bool {
        let Some(Yaml::String(path)) = value else {
            return false;
        };
        let Some(updated) = self.target(original, path, true) else {
            return false;
        };
        *path = updated;
        true
    }

    fn fields(&self, original: &str, meta: &mut Mapping) -> bool {
        let mut changed = false;
        for key in ["resource", "computation", "superseded_by"] {
            changed |= self.field(original, meta.get_mut(key));
        }
        for key in ["executor", "attester"] {
            if let Some(info) = meta.get_mut(key) {
                changed |= self.field(original, info.get_mut("resource"));
            }
        }
        if let Some(sources) = meta.get_mut("sources") {
            let entries = match sources {
                Yaml::Sequence(entries) => entries.as_mut_slice(),
                entry => std::slice::from_mut(entry),
            };
            for entry in entries {
                changed |= self.field(original, entry.get_mut("resource"));
            }
        }
        changed
    }
    fn wiki(&self, original: &str, raw: &str) -> Option<String> {
        let path = self.records.resolve_body_link(original, raw).ok()?;
        let (target, alias) = records::split_wiki_alias(raw);
        let (file, anchor) = target.split_once('#').unwrap_or((target, ""));
        let label = alias.unwrap_or_else(|| {
            if file.is_empty() {
                anchor.trim_start_matches('^')
            } else {
                file.rsplit('/').next().unwrap_or(file)
            }
        });
        let mut href = if path == original && !anchor.is_empty() {
            String::new()
        } else {
            self.target(original, &format!("/{}", encode(&path)), false)?
        };
        if !anchor.is_empty() {
            href.push('#');
            if let Some(id) = anchor.strip_prefix('^') {
                href.push_str(&encode(id));
            } else if anchor.contains('#') {
                let id = self.nested_headings.get(&path)?.by_reference.get(anchor)?;
                href.push_str(&encode(id));
            } else {
                href.push_str(&encode(&heading_slug(anchor)));
            }
        }
        Some(format!("[{label}]({href})"))
    }

    fn inline(&self, original: &str, link: &str) -> Option<String> {
        static LINK: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\A\[([^\]]+)\]\(([^)]+)\)\z").unwrap());
        let matched = LINK.captures(link)?;
        let target = self.target(original, &matched[2], false)?;
        Some(format!("[{}]({target})", &matched[1]))
    }

    fn body(&self, original: &str, body: &str) -> String {
        let prose = Prose::new(body);
        let parser = prose.parser();
        let mut edits: Vec<_> = parser
            .reference_definitions()
            .iter()
            .filter_map(|(_, definition)| {
                let span = prose.source_range(definition.span.clone())?;
                let replacement =
                    self.reference(original, &body[span.clone()], &definition.dest)?;
                Some((span, replacement))
            })
            .collect();
        for (event, span) in parser.into_offset_iter() {
            if let Some((span, raw)) = prose.wiki_link(&event, span.clone()) {
                if let Some(replacement) = self.wiki(original, raw) {
                    edits.push((span, replacement));
                }
            } else if matches!(
                event,
                Event::Start(Tag::Link {
                    link_type: LinkType::Inline,
                    ..
                })
            ) && let Some(span) = prose.source_range(span)
                && let Some(replacement) = self.inline(original, &body[span.clone()])
            {
                edits.push((span, replacement));
            }
        }
        edits.extend(
            prose
                .block_anchors()
                .map(|(span, id)| (span, format!("<a id=\"{id}\"></a>"))),
        );
        if let Some(anchors) = self.nested_headings.get(original) {
            edits.extend(prose.headings().into_iter().enumerate().filter_map(
                |(index, heading)| {
                    let id = anchors.by_heading.get(&index)?;
                    let end = heading.content_end;
                    Some((end..end, format!(" <a id=\"{id}\"></a>")))
                },
            ));
        }
        edits.sort_unstable_by_key(|(span, _)| (span.start, span.end));
        let mut output = String::with_capacity(body.len());
        let mut cursor = 0;
        for (span, replacement) in edits {
            if span.start < cursor {
                continue;
            }
            output.push_str(&body[cursor..span.start]);
            output.push_str(&replacement);
            cursor = span.end;
        }
        output.push_str(&body[cursor..]);
        output
    }
}

pub(crate) fn heading_slug(title: &str) -> String {
    title
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|ch| {
            if ch.is_whitespace() {
                Some('-')
            } else {
                (ch.is_alphanumeric() || matches!(ch, '-' | '_')).then_some(ch)
            }
        })
        .collect()
}

fn legacy_paths(meta: &Mapping) -> bool {
    let Some(version) = meta.get("okf_version") else {
        return true;
    };
    if let Some(version) = version.as_str() {
        return version.split_once('.').is_some_and(|(major, minor)| {
            major.parse::<u32>() == Ok(0) && minor.parse::<u32>().is_ok_and(|minor| minor <= 2)
        });
    }
    version
        .as_f64()
        .is_some_and(|number| (0.0..=0.2).contains(&number))
}

fn frontmatter(meta: &Mapping) -> Result<String> {
    Ok(format!("---\n{}---\n", serde_yaml::to_string(meta)?))
}

pub fn export(workspace: &Workspace, raw_output: &str) -> Result<Value> {
    let output = destination(workspace, raw_output)?;
    let inventory = profile::inventory(workspace)?;
    let check = profile::inspect_paths(workspace, &inventory)?;
    ensure!(
        check.errors.is_empty(),
        "Fix authored document profile before export: {:?}",
        check.errors
    );
    // Reject links before copying any attachment, including links in otherwise omitted directories.
    for path in &inventory {
        workspace.path(path)?;
    }
    let authored = inventory
        .iter()
        .filter(|p| profile::authored(p) && !profile::hidden(Path::new(p)))
        .cloned()
        .collect::<Vec<_>>();
    let skills = inventory
        .iter()
        .filter(|p| {
            p.starts_with(".agents/skills/")
                && p.ends_with("/SKILL.md")
                && p.split('/').count() == 4
        })
        .cloned()
        .collect::<Vec<_>>();
    let mut mapping: BTreeMap<String, String> =
        authored.iter().map(|p| (p.clone(), p.clone())).collect();
    for path in &skills {
        let name = Path::new(path)
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy();
        let dest = format!("90_Agent/Skills/{name}.md");
        ensure!(
            !mapping.values().any(|p| p == &dest),
            "Skill export conflicts with authored document: {dest}"
        );
        mapping.insert(path.clone(), dest);
    }
    let concepts = mapping.keys().cloned().collect::<BTreeSet<_>>();
    for path in &inventory {
        if path == crate::vault::starter::MARKER
            || concepts.contains(path)
            || profile::hidden(Path::new(path))
            || path.ends_with(".pyc")
        {
            continue;
        }
        let dest = if path.ends_with(".md") {
            format!("{path}.txt")
        } else {
            path.clone()
        };
        ensure!(
            !mapping.values().any(|p| p == &dest),
            "Export attachment path collision: {dest}"
        );
        mapping.insert(path.clone(), dest);
    }
    fs::create_dir_all(output.parent().context("Missing export parent")?)?;
    let stage = tempfile::tempdir_in(output.parent().unwrap())?;
    let bundle = Workspace::at(stage.path().to_owned());
    for (source, dest) in &mapping {
        if concepts.contains(source) {
            continue;
        }
        let dest = bundle.path(dest)?;
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(workspace.path(source)?, dest)?;
    }
    let root_index = if mapping.contains_key("index.md") {
        profile::read_text(workspace, "index.md")?
    } else {
        String::new()
    };
    let (meta, _) = profile::frontmatter(&root_index)?;
    let (index_header, mut bundle_meta) = meta.unwrap_or(("", Mapping::new()));
    let mut links = Links {
        workspace,
        records: Records::for_validation(workspace, vec![], inventory.clone()),
        mapping: &mapping,
        legacy_fields: legacy_paths(&bundle_meta),
        nested_headings: BTreeMap::new(),
    };
    links.nested_headings = links.plan_nested_headings(&concepts)?;
    let version = Yaml::String(profile::VERSION.into());
    let changed = bundle_meta
        .insert("okf_version".into(), version.clone())
        .as_ref()
        != Some(&version);
    let license_changed =
        mapping.contains_key("index.md") && links.field("index.md", bundle_meta.get_mut("license"));
    let mut index = if changed || license_changed {
        frontmatter(&bundle_meta)?
    } else {
        index_header.to_owned()
    };
    index.push_str("\n# Project knowledge\n\n");
    for (original, is_skill) in authored
        .iter()
        .map(|p| (p, false))
        .chain(skills.iter().map(|p| (p, true)))
    {
        if original == "index.md" {
            continue;
        }
        let source = profile::read_text(workspace, original)?;
        if let Some(anchors) = links.nested_headings.get(original) {
            ensure!(
                hash(source.as_bytes()) == anchors.source_hash,
                "Heading target changed during export: {original}"
            );
        }
        let dest = bundle.path(&mapping[original])?;
        if reserved_body(original) {
            atomic_write(&dest, links.body(original, &source).as_bytes())?;
            continue;
        }
        let (header, meta, body) = if is_skill {
            let (meta, body) = parse_note(&source)?;
            let name = records::string(&meta, "name")?;
            let description = records::string(&meta, "description")?;
            let meta = [
                ("type", "Agent Skill"),
                ("title", &name),
                ("description", &description),
                ("language", "en"),
                ("skill_name", &name),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
            let header = frontmatter(&meta)?;
            let body = format!(
                "\n> Knowledge representation of a Skill. Use the working Vault for native Skill invocation.\n\n{body}"
            );
            (header, meta, body)
        } else {
            let (meta, body) = profile::frontmatter(&source)?;
            let (header, mut meta) = meta.context("Concept needs frontmatter")?;
            let header = if links.fields(original, &mut meta) {
                frontmatter(&meta)?
            } else {
                header.to_owned()
            };
            (header, meta, body.to_owned())
        };
        let label = meta.get("title").and_then(Yaml::as_str).unwrap_or(original);
        let description = meta
            .get("description")
            .or_else(|| meta.get("type"))
            .and_then(Yaml::as_str)
            .unwrap_or("Agent Skill");
        let mut body = links.body(original, &body);
        let mut refs = BTreeSet::new();
        for raw in records::wiki_refs(&serde_yaml::to_string(&meta)?) {
            if let Ok(target) = links.records.resolve_path(raw) {
                refs.insert(format!(
                    "[{}]({})",
                    Path::new(&target).file_stem().unwrap().to_string_lossy(),
                    links.href(original, &format!("/{}", encode(&target)))
                ));
            }
        }
        if !refs.is_empty() {
            body.push_str(&format!(
                "\n\n## Related records\n\n{}\n",
                refs.iter()
                    .map(|r| format!("- {r}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        atomic_write(&dest, format!("{header}{body}").as_bytes())?;
        index.push_str(&format!(
            "- [{label}]({}) - {description}\n",
            encode(&mapping[original])
        ));
    }
    atomic_write(&bundle.path("index.md")?, index.as_bytes())?;
    atomic_write(&bundle.path("export-map.json")?,serde_json::to_vec_pretty(&json!({"created_at":records::timestamp(),"source_spec":profile::SPEC,"paths":mapping,"note":"Raw .md attachments are exact bytes with a .txt suffix; native Skill adapters are exported as concepts."}))?.as_slice())?;
    let result = profile::check_bundle(&bundle.root)?;
    ensure!(
        result.conformant,
        "Export failed structural validation: {:?}",
        result.errors
    );
    atomic_write(
        &bundle.path("validation.json")?,
        serde_json::to_vec_pretty(&result)?.as_slice(),
    )?;
    // Reserve a fresh destination; never replace an earlier published bundle.
    fs::create_dir(&output)
        .context("Export destination was created during export; use a new directory")?;
    if let Err(error) = fs::rename(stage.path(), &output) {
        let _ = fs::remove_dir(&output);
        return Err(error.into());
    }
    Ok(serde_json::to_value(result)?)
}
