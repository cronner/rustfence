//! Auto-organize rules: send desktop items that match a rule into a named fence.
//!
//! Rules are pure data and pure matching functions so they can be unit-tested without Win32.

use serde::{Deserialize, Serialize};

use crate::model::DesktopItem;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleKind {
    /// Match both files and folders.
    #[default]
    Any,
    /// Match files only.
    Files,
    /// Match folders only.
    Folders,
}

/// One auto-organize rule. All non-empty conditions must match.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    #[serde(default)]
    pub id: u64,
    /// Title of the fence that matching items are moved into.
    #[serde(default)]
    pub fence: String,
    /// File extensions without dots, for example `["pdf", "docx"]`; empty matches any.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Case-insensitive substring of the display name; empty matches any.
    #[serde(default)]
    pub name_contains: String,
    /// Case-insensitive substring of the full path; empty matches any.
    #[serde(default)]
    pub path_contains: String,
    #[serde(default)]
    pub kind: RuleKind,
}

impl Rule {
    /// Trim text fields and normalise extensions (lowercase, no leading dots, no duplicates).
    pub fn normalize(&mut self) {
        self.fence = self.fence.trim().to_string();
        self.name_contains = self.name_contains.trim().to_string();
        self.path_contains = self.path_contains.trim().to_string();
        self.extensions = parse_extensions(&self.extensions.join(","));
    }

    /// True when the rule has a target fence and every condition matches `item`.
    pub fn matches(&self, item: &DesktopItem) -> bool {
        if self.fence.trim().is_empty() {
            return false;
        }
        match self.kind {
            RuleKind::Any => {}
            RuleKind::Files if item.is_dir => return false,
            RuleKind::Folders if !item.is_dir => return false,
            RuleKind::Files | RuleKind::Folders => {}
        }
        if !self.extensions.is_empty() {
            let ext = item.ext.trim_start_matches('.').to_ascii_lowercase();
            let wanted = self
                .extensions
                .iter()
                .any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(&ext));
            if !wanted {
                return false;
            }
        }
        let name = self.name_contains.trim();
        if !name.is_empty() && !contains_ignore_case(&item.name, name) {
            return false;
        }
        let path = self.path_contains.trim();
        path.is_empty() || contains_ignore_case(&item.key, path)
    }

    /// Short one-line description for lists and menus.
    pub fn summary(&self) -> String {
        let fence = self.fence.trim();
        let mut parts: Vec<String> = Vec::new();
        if !self.extensions.is_empty() {
            parts.push(format_extensions(&self.extensions));
        }
        if !self.name_contains.trim().is_empty() {
            parts.push(format!("name has {}", self.name_contains.trim()));
        }
        if !self.path_contains.trim().is_empty() {
            parts.push(format!("path has {}", self.path_contains.trim()));
        }
        match self.kind {
            RuleKind::Any => {}
            RuleKind::Files => parts.push("files only".to_string()),
            RuleKind::Folders => parts.push("folders only".to_string()),
        }
        if parts.is_empty() {
            parts.push("all items".to_string());
        }
        format!("{fence}: {}", parts.join("; "))
    }
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// Parse a user-typed extension list (`.pdf, docx; txt` or `pdf docx`) into normalised
/// lowercase extensions without dots, keeping order and dropping duplicates.
pub fn parse_extensions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let ext = raw.trim().trim_start_matches('.').to_ascii_lowercase();
        if !ext.is_empty() && !out.contains(&ext) {
            out.push(ext);
        }
    }
    out
}

/// Format extensions for an edit box, for example `.pdf, .docx`.
pub fn format_extensions(exts: &[String]) -> String {
    exts.iter()
        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .map(|e| format!(".{e}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, is_dir: bool) -> DesktopItem {
        let ext = if is_dir {
            String::new()
        } else {
            name.rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default()
        };
        DesktopItem {
            key: format!("C:\\Users\\me\\Desktop\\{name}"),
            name: name.to_string(),
            is_dir,
            category: "other",
            ext,
            modified: 0,
            size: 0,
        }
    }

    #[test]
    fn a_rule_without_a_fence_never_matches() {
        let rule = Rule::default();
        assert!(!rule.matches(&item("note.txt", false)));
    }

    #[test]
    fn empty_conditions_match_every_item() {
        let rule = Rule {
            fence: "Everything".into(),
            ..Default::default()
        };
        assert!(rule.matches(&item("note.txt", false)));
        assert!(rule.matches(&item("Folder", true)));
        assert_eq!(rule.summary(), "Everything: all items");
    }

    #[test]
    fn all_conditions_must_match() {
        let rule = Rule {
            fence: "Work".into(),
            extensions: vec!["pdf".into(), ".DOCX".into()],
            name_contains: "invoice".into(),
            path_contains: "desktop".into(),
            kind: RuleKind::Files,
            ..Default::default()
        };
        assert!(rule.matches(&item("Invoice 42.pdf", false)));
        assert!(rule.matches(&item("INVOICE.docx", false)));
        assert!(!rule.matches(&item("Invoice 42.pdf", true)));
        assert!(!rule.matches(&item("Invoice 42.txt", false)));
        assert!(!rule.matches(&item("Report.pdf", false)));
        let mut wrong_path = item("Invoice 42.pdf", false);
        wrong_path.key = "D:\\Archive\\Invoice 42.pdf".into();
        assert!(!rule.matches(&wrong_path));
    }

    #[test]
    fn kind_filters_folders_and_files() {
        let folders = Rule {
            fence: "Folders".into(),
            kind: RuleKind::Folders,
            ..Default::default()
        };
        let files = Rule {
            fence: "Files".into(),
            kind: RuleKind::Files,
            ..Default::default()
        };
        assert!(folders.matches(&item("Stuff", true)));
        assert!(!folders.matches(&item("note.txt", false)));
        assert!(files.matches(&item("note.txt", false)));
        assert!(!files.matches(&item("Stuff", true)));
    }

    #[test]
    fn matching_is_case_insensitive_for_name_and_path() {
        let rule = Rule {
            fence: "Tax".into(),
            name_contains: "InVoIcE".into(),
            path_contains: "DESKTOP".into(),
            ..Default::default()
        };
        assert!(rule.matches(&item("invoice.pdf", false)));
        assert!(!rule.matches(&item("receipt.pdf", false)));
    }

    #[test]
    fn normalize_trims_and_normalises_extensions() {
        let mut rule = Rule {
            id: 7,
            fence: "  Work  ".into(),
            extensions: vec![".PDF".into(), " docx ".into(), "pdf".into(), ".".into()],
            name_contains: "  invoice ".into(),
            path_contains: "  Desktop\\Work ".into(),
            kind: RuleKind::Any,
        };
        rule.normalize();
        assert_eq!(rule.fence, "Work");
        assert_eq!(rule.name_contains, "invoice");
        assert_eq!(rule.path_contains, "Desktop\\Work");
        assert_eq!(rule.extensions, vec!["pdf", "docx"]);
        assert_eq!(rule.id, 7);
    }

    #[test]
    fn extensions_parse_and_format() {
        assert_eq!(
            parse_extensions(".pdf, docx;TXT  pdf\nmd"),
            vec!["pdf", "docx", "txt", "md"]
        );
        assert!(parse_extensions(" , ; . ").is_empty());
        assert_eq!(
            format_extensions(&["pdf".into(), ".DOCX".into(), "txt".into()]),
            ".pdf, .docx, .txt"
        );
        assert_eq!(format_extensions(&[]), "");
    }

    #[test]
    fn summary_describes_conditions() {
        let rule = Rule {
            fence: "Work".into(),
            extensions: vec!["pdf".into(), "docx".into()],
            name_contains: "invoice".into(),
            path_contains: String::new(),
            kind: RuleKind::Folders,
            ..Default::default()
        };
        assert_eq!(
            rule.summary(),
            "Work: .pdf, .docx; name has invoice; folders only"
        );
        let files = Rule {
            fence: "Files".into(),
            kind: RuleKind::Files,
            ..Default::default()
        };
        assert_eq!(files.summary(), "Files: files only");
    }
}
