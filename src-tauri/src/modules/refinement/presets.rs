//! Prompt presets: what one is, the built-in ones, and the operations on the
//! user's own list. Pure functions, no I/O.
//!
//! A preset is `Clean` (the guard rules of `guard::check` apply: the answer
//! must keep the sense of what was said, and no spoken word is respelled),
//! `Grammar` (the same, except that a word may be corrected: das to dass) or
//! `Rewrite` (only the basic checks of `guard::sane` apply, because a summary
//! would break every clean rule). Only `minimal` and `copy_words` are built in (table below); every
//! other preset is the user's, in `modules.refinement.presets`: own, imported,
//! and the five of the old app (`LEGACY`, put there once by `seed`).

use serde::{Deserialize, Serialize};

/// Measured in M10 (docs/TECH-CHECK.md): the only prompt that never translated.
pub const PROMPT_MINIMAL: &str = "You clean up dictated text. Remove filler words (for example \"ähm\", \"äh\", \"uh\", \"um\") and spoken self-corrections: when the speaker corrects themselves, keep only the corrected version. Keep the language of every sentence exactly as spoken: German stays German, English stays English, mixed stays mixed. Never translate. Never add, answer, explain or reorder anything. Keep all other words unchanged. Output only the cleaned text.";

/// Also adds punctuation and paragraphs; closest to a clean result on Qwen, but it may translate a phrase.
pub const PROMPT_COPY_WORDS: &str = "You are a copy editor for dictated text, not a translator and not a rewriter. Copy the input word for word, in the same language, in the same order. Only do these three things: (1) delete filler words such as \"ähm\", \"äh\", \"uh\", \"um\" and empty interjections like \"also,\" or \"genau,\" used as filler; (2) when the speaker corrects themselves (\"no wait\", \"nein\", \"ich meine\"), delete the corrected-away words and keep the correction; (3) add punctuation and capitalisation, and a blank line where the topic changes. Every other word must stay exactly as written. German sentences stay German, English sentences stay English, even when they alternate. Output only the resulting text.";

/// The language line of the old app's presets (its "preserve source
/// language"): the old app appended a line to every built-in preset except
/// `llm_prompt`. Here it is part of the stored text, so what is sent is what
/// the editor shows. The wording is stronger than the old line ("Detect the
/// input language and keep it unchanged ..."): with Qwen3.5-4B that line let a
/// summary of a German text come out in English (M10 text 08, 2026-11-23); this
/// one kept German in the summary and the task list.
macro_rules! keep_language {
    () => {
        "Write the result in the same language as the transcript: a German transcript gives a German result, an English one an English result, and in a mixed transcript every part keeps its own language. Do not translate anything."
    };
}
pub const KEEP_LANGUAGE: &str = keep_language!();

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The answer must keep the sense: language, negations, numbers, names,
    /// and every spoken word as it was spoken (a copy edit).
    #[default]
    Clean,
    /// As `Clean`, but a word may be corrected (grammar, spelling).
    Grammar,
    /// The answer may be anything (summary, task list, a prompt).
    Rewrite,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    BuiltIn,
    Imported,
    #[default]
    User,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub kind: Kind,
    pub origin: Origin,
}

pub struct Builtin {
    pub id: &'static str,
    pub name: &'static str,
    pub hint: &'static str,
    pub prompt: &'static str,
    pub kind: Kind,
}

/// The two measured presets, the only built-in ones. Order is the order in the list.
pub const BUILTIN: &[Builtin] = &[
    Builtin {
        id: "minimal",
        name: "Minimal",
        hint: "Removes fillers and self-corrections, changes nothing else. The safest choice; verb forms may still change (wollte to möchte).",
        prompt: PROMPT_MINIMAL,
        kind: Kind::Clean,
    },
    Builtin {
        id: "copy_words",
        name: "Copy words",
        hint: "Also adds punctuation and paragraphs. It can reword a phrase now and then; such results are discarded, small changes like wollte to möchte are not.",
        prompt: PROMPT_COPY_WORDS,
        kind: Kind::Clean,
    },
];

/// A preset of the old Trispr Flow that was built in here until 0.3. Now the
/// user's own (editable, deletable): `seed` puts them into the list once.
pub struct Legacy {
    pub id: &'static str,
    pub name: &'static str,
    pub prompt: &'static str,
    pub kind: Kind,
}

/// The old app's five presets (English texts, unabridged, plus its language lock).
pub const LEGACY: &[Legacy] = &[
    Legacy {
        id: "wording",
        name: "Wording",
        prompt: concat!("You are editing a speech-to-text transcript. Improve grammar, punctuation, capitalization, and wording clarity while preserving meaning and tone. Do not summarize. Do not add facts. Do not remove technical details. Keep names, numbers, units, and file paths unchanged unless clearly wrong. Return only the final corrected transcript.", "\n\n", keep_language!()),
        kind: Kind::Grammar,
    },
    Legacy {
        id: "summary",
        name: "Summary",
        prompt: concat!("Summarize this transcript into 3 to 6 concise bullet points. Preserve key facts, numbers, names, and decisions. Do not invent information. If something is uncertain, state it cautiously. Return only the bullet list.", "\n\n", keep_language!()),
        kind: Kind::Rewrite,
    },
    Legacy {
        id: "action_items",
        name: "Action items",
        prompt: concat!("Convert this transcript into actionable tasks. Use bullets with format: [Action] [Owner?] [Due?] [Notes]. Preserve technical wording and constraints. If owner or due date is missing, mark it as unknown. Return only the action list.", "\n\n", keep_language!()),
        kind: Kind::Rewrite,
    },
    Legacy {
        id: "technical_specs",
        name: "Technical specs",
        prompt: concat!("Rewrite this transcript in technical specification style. Keep exact numbers, units, versions, APIs, constraints, and file paths. Structure output with short sections: Goal, Inputs, Outputs, Constraints, Open Questions. Do not invent missing values. Return only the structured result.", "\n\n", keep_language!()),
        kind: Kind::Rewrite,
    },
    Legacy {
        id: "llm_prompt",
        name: "LLM prompt",
        prompt: "You are an expert prompt engineer. Convert the following spoken dictation into a precise, high-quality prompt for a large language model.\n\nA well-structured prompt must include:\n1. A clear role or persona (e.g. \"You are a...\")\n2. An unambiguous task description\n3. Relevant context, background, or constraints\n4. Desired output format (if applicable)\n\nRules:\n- Always write the resulting prompt in English, regardless of the input language.\n- Do not explain, comment, or add preamble.\n- Do not address the speaker or reference this conversation.\n- Return only the final ready-to-use prompt, nothing else.",
        kind: Kind::Rewrite,
    },
];

pub const DEFAULT_ID: &str = "minimal";
pub const MAX_PRESETS: usize = 40;
pub const MAX_NAME_CHARS: usize = 48;
/// The model context is 4096 tokens and holds the dictation as well.
pub const MAX_PROMPT_CHARS: usize = 4000;

pub fn builtin(id: &str) -> Option<&'static Builtin> {
    BUILTIN.iter().find(|b| b.id == id)
}

pub fn legacy(id: &str) -> Option<&'static Legacy> {
    LEGACY.iter().find(|l| l.id == id)
}

/// The old preset's text without the language lock: what the old app stored as
/// the factory default, so an unchanged "override" can be told from a real one.
pub fn factory_text(l: &Legacy) -> &str {
    l.prompt
        .strip_suffix(KEEP_LANGUAGE)
        .map_or(l.prompt, str::trim_end)
}

/// Put the old app's presets (all, or only `only`) at the head of the user's
/// list as their own, with their old ids, so an active one stays active. One
/// whose id is there is left alone. The caller keeps a flag: what the user
/// deletes afterwards must not come back. A full list takes only the one
/// asked for with `only` (the active one), over the cap: it must not be lost.
pub fn seed(stored: &mut Vec<Preset>, only: Option<&str>) {
    let mut at = 0;
    for l in LEGACY.iter().filter(|l| only.is_none_or(|o| o == l.id)) {
        let full = stored.len() >= MAX_PRESETS && only.is_none();
        if stored.iter().any(|p| p.id == l.id) || full {
            continue;
        }
        let name = free_name(stored, l.name);
        let (id, prompt, kind) = (l.id.into(), l.prompt.into(), l.kind);
        let origin = Origin::User;
        stored.insert(
            at,
            Preset {
                id,
                name,
                prompt,
                kind,
                origin,
            },
        );
        at += 1;
    }
}

impl From<&Builtin> for Preset {
    fn from(b: &Builtin) -> Self {
        Preset {
            id: b.id.into(),
            name: b.name.into(),
            prompt: b.prompt.into(),
            kind: b.kind,
            origin: Origin::BuiltIn,
        }
    }
}

/// Built-in presets first, then the stored ones.
pub fn all(stored: &[Preset]) -> Vec<Preset> {
    BUILTIN
        .iter()
        .map(Preset::from)
        .chain(stored.iter().cloned())
        .collect()
}

pub fn find(stored: &[Preset], id: &str) -> Option<Preset> {
    builtin(id)
        .map(Preset::from)
        .or_else(|| stored.iter().find(|p| p.id == id).cloned())
}

/// What the user's list may hold: every entry with a name, a prompt and an id
/// of its own. Anything else (hand edits, an older file) is dropped.
pub fn sanitize(list: &mut Vec<Preset>) {
    let mut seen = std::collections::HashSet::new();
    list.retain_mut(|p| {
        p.id = p.id.trim().to_string();
        p.name = p.name.trim().to_string();
        p.prompt = p.prompt.trim().to_string();
        if p.origin == Origin::BuiltIn {
            p.origin = Origin::User;
        }
        !p.id.is_empty()
            && !p.name.is_empty()
            && !p.prompt.is_empty()
            && builtin(&p.id).is_none()
            && seen.insert(p.id.clone())
    });
    // The cap is for what the user adds; the old app's presets may sit above it.
    list.truncate(MAX_PRESETS + LEGACY.len());
}

fn name_taken(stored: &[Preset], name: &str, except: Option<&str>) -> bool {
    let same = |n: &str| n.to_lowercase() == name.to_lowercase();
    BUILTIN.iter().any(|b| same(b.name))
        || stored
            .iter()
            .any(|p| same(&p.name) && Some(p.id.as_str()) != except)
}

/// Name and prompt as stored, or the sentence that says what is wrong.
fn check_fields(name: &str, prompt: &str) -> Result<(String, String), String> {
    let (name, prompt) = (name.trim(), prompt.trim());
    if name.is_empty() {
        return Err("Give the preset a name.".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "The name is too long ({MAX_NAME_CHARS} characters at most)."
        ));
    }
    if prompt.is_empty() {
        return Err("The prompt is empty.".into());
    }
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(format!(
            "The prompt is too long ({MAX_PROMPT_CHARS} characters at most)."
        ));
    }
    Ok((name.into(), prompt.into()))
}

/// First free `<prefix>-<n>`.
pub fn new_id(stored: &[Preset], prefix: &str) -> String {
    (1..)
        .map(|n| format!("{prefix}-{n}"))
        .find(|id| !stored.iter().any(|p| &p.id == id))
        .unwrap_or_default()
}

/// `name`, or `name (2)`, `name (3)` ... when it is taken.
pub fn free_name(stored: &[Preset], name: &str) -> String {
    let mut out = name.to_string();
    let mut n = 1;
    while name_taken(stored, &out, None) {
        n += 1;
        out = format!("{name} ({n})");
    }
    out
}

pub fn add(
    stored: &mut Vec<Preset>,
    name: &str,
    prompt: &str,
    kind: Kind,
) -> Result<String, String> {
    let (name, prompt) = check_fields(name, prompt)?;
    if stored.len() >= MAX_PRESETS {
        return Err(format!(
            "At most {MAX_PRESETS} own presets. Delete one first."
        ));
    }
    if name_taken(stored, &name, None) {
        return Err("Another preset already has this name.".into());
    }
    let id = new_id(stored, "user");
    stored.push(Preset {
        id: id.clone(),
        name,
        prompt,
        kind,
        origin: Origin::User,
    });
    Ok(id)
}

/// Change what is given; built-in presets stay as they are.
pub fn update(
    stored: &mut [Preset],
    id: &str,
    name: Option<&str>,
    prompt: Option<&str>,
    kind: Option<Kind>,
) -> Result<(), String> {
    if builtin(id).is_some() {
        return Err("Built-in presets cannot be changed. Make a copy to edit it.".into());
    }
    let at = stored
        .iter()
        .position(|p| p.id == id)
        .ok_or("This preset is gone.")?;
    let (name, prompt) = check_fields(
        name.unwrap_or(&stored[at].name),
        prompt.unwrap_or(&stored[at].prompt),
    )?;
    if name_taken(stored, &name, Some(id)) {
        return Err("Another preset already has this name.".into());
    }
    let p = &mut stored[at];
    (p.name, p.prompt) = (name, prompt);
    p.kind = kind.unwrap_or(p.kind);
    Ok(())
}

pub fn remove(stored: &mut Vec<Preset>, id: &str) -> Result<(), String> {
    if builtin(id).is_some() {
        return Err("Built-in presets cannot be deleted.".into());
    }
    let before = stored.len();
    stored.retain(|p| p.id != id);
    (stored.len() < before)
        .then_some(())
        .ok_or_else(|| "This preset is gone.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: &str, name: &str, prompt: &str) -> Preset {
        Preset {
            id: id.into(),
            name: name.into(),
            prompt: prompt.into(),
            kind: Kind::Clean,
            origin: Origin::User,
        }
    }

    #[test]
    fn minimal_and_copy_words_match_the_measured_prompt_files() {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tools/measure/dictations/prompts/"
        );
        for (name, text) in [
            ("b-minimal.txt", PROMPT_MINIMAL),
            ("e-copy-words.txt", PROMPT_COPY_WORDS),
        ] {
            let file = std::fs::read_to_string(format!("{dir}{name}")).unwrap();
            assert_eq!(file.trim(), text, "{name} drifted from the constant");
        }
    }

    #[test]
    fn only_the_two_measured_presets_are_built_in() {
        let ids: Vec<_> = BUILTIN.iter().map(|b| b.id).collect();
        assert_eq!(ids, ["minimal", "copy_words"]);
        assert_eq!(ids[0], DEFAULT_ID);
        assert!(BUILTIN
            .iter()
            .all(|b| !b.prompt.is_empty() && !b.hint.is_empty() && b.hint.ends_with('.')));
        // the five of the old app, so an import can name them
        let old: Vec<_> = LEGACY.iter().map(|l| l.id).collect();
        assert_eq!(
            old,
            [
                "wording",
                "summary",
                "action_items",
                "technical_specs",
                "llm_prompt"
            ]
        );
        assert!(old.iter().all(|id| builtin(id).is_none()));
        assert_eq!(legacy("wording").unwrap().kind, Kind::Grammar);
        assert_eq!(legacy("summary").unwrap().kind, Kind::Rewrite);
    }

    #[test]
    fn the_old_texts_are_kept_whole_and_get_a_language_line_like_in_the_old_app() {
        let wording = legacy("wording").unwrap();
        assert!(wording
            .prompt
            .starts_with("You are editing a speech-to-text transcript."));
        assert!(wording
            .prompt
            .contains("Return only the final corrected transcript."));
        assert!(wording.prompt.ends_with(KEEP_LANGUAGE));
        assert!(factory_text(wording).ends_with("corrected transcript."));
        // the old app sent llm_prompt without the lock: it always answers in English
        let llm = legacy("llm_prompt").unwrap();
        assert!(!llm.prompt.contains(KEEP_LANGUAGE));
        assert_eq!(factory_text(llm), llm.prompt);
        assert!(llm
            .prompt
            .contains("Always write the resulting prompt in English"));
    }

    #[test]
    fn seed_puts_the_old_presets_first_as_the_users_own_and_never_twice() {
        let mut list = vec![user("user-1", "Mine", "p"), user("summary", "Taken", "q")];
        seed(&mut list, None);
        let ids: Vec<_> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "wording",
                "action_items",
                "technical_specs",
                "llm_prompt",
                "user-1",
                "summary"
            ],
            "in front of the user's own, an id that is there stays as it is"
        );
        assert!(list[..4].iter().all(|p| p.origin == Origin::User));
        assert_eq!(list[1].kind, Kind::Rewrite);
        assert_eq!(list[1].prompt, legacy("action_items").unwrap().prompt);
        assert_eq!(list[5].prompt, "q");
        // one by one, with a name that is taken: a number
        let mut one = vec![user("a", "summary", "x")];
        seed(&mut one, Some("summary"));
        assert_eq!(one[0].id, "summary");
        assert_eq!(one[0].name, "Summary (2)");
        assert_eq!(one.len(), 2);
        seed(&mut one, Some("summary"));
        assert_eq!(one.len(), 2);
        // the list stays within its cap
        let mut full: Vec<Preset> = (0..MAX_PRESETS)
            .map(|n| user(&format!("u{n}"), &format!("P{n}"), "x"))
            .collect();
        seed(&mut full, None);
        assert_eq!(full.len(), MAX_PRESETS);
    }

    #[test]
    fn add_update_and_remove_check_their_input() {
        let mut list = Vec::new();
        let id = add(&mut list, "  My style ", " Make it formal. ", Kind::Rewrite).unwrap();
        assert_eq!(id, "user-1");
        assert_eq!(list[0].name, "My style");
        assert_eq!(list[0].prompt, "Make it formal.");
        assert_eq!(list[0].origin, Origin::User);
        assert_eq!(
            add(&mut list, "Second", "x", Kind::Clean).unwrap(),
            "user-2"
        );
        for (name, prompt, why) in [
            ("", "x", "Give the preset a name."),
            ("a", "  ", "The prompt is empty."),
            ("my STYLE", "x", "Another preset already has this name."),
            ("copy WORDS", "x", "Another preset already has this name."),
        ] {
            assert_eq!(add(&mut list, name, prompt, Kind::Clean).unwrap_err(), why);
        }
        assert!(add(&mut list, &"n".repeat(49), "x", Kind::Clean).is_err());
        assert!(add(&mut list, "long", &"p".repeat(4001), Kind::Clean).is_err());
        assert_eq!(list.len(), 2, "refused input changes nothing");

        // rename, edit, switch the kind; keep what is not given
        update(&mut list, "user-1", Some("Formal"), None, None).unwrap();
        update(
            &mut list,
            "user-1",
            None,
            Some("Be formal."),
            Some(Kind::Clean),
        )
        .unwrap();
        assert_eq!(
            (list[0].name.as_str(), list[0].prompt.as_str(), list[0].kind),
            ("Formal", "Be formal.", Kind::Clean)
        );
        // a name stays yours, another's is taken
        update(&mut list, "user-1", Some("formal"), None, None).unwrap();
        assert!(update(&mut list, "user-1", Some("Second"), None, None).is_err());
        assert!(update(&mut list, "nope", None, None, None).is_err());
        assert!(update(&mut list, "minimal", Some("x"), None, None).is_err());

        remove(&mut list, "user-1").unwrap();
        assert!(remove(&mut list, "user-1").is_err());
        assert!(remove(&mut list, "copy_words").is_err());
        assert_eq!(list.len(), 1);
        // ids are not reused while one of them is taken
        assert_eq!(add(&mut list, "Third", "x", Kind::Clean).unwrap(), "user-1");
        assert_eq!(
            add(&mut list, "Fourth", "x", Kind::Clean).unwrap(),
            "user-3"
        );
    }

    #[test]
    fn the_list_is_capped() {
        let mut list: Vec<Preset> = (0..MAX_PRESETS)
            .map(|n| user(&format!("u{n}"), &format!("P{n}"), "x"))
            .collect();
        assert!(add(&mut list, "One more", "x", Kind::Clean).is_err());
        // what the user adds stops at the cap; the old app's five may sit above it
        for n in 0..=LEGACY.len() {
            list.push(user(&format!("extra{n}"), &format!("Extra {n}"), "x"));
        }
        sanitize(&mut list);
        assert_eq!(list.len(), MAX_PRESETS + LEGACY.len());
    }

    #[test]
    fn sanitize_drops_what_cannot_be_used() {
        let mut list = vec![
            user("a", "A", "text"),
            user("a", "Again", "text"),
            user("", "No id", "text"),
            user("b", " ", "text"),
            user("c", "No prompt", "  "),
            user("copy_words", "Shadow", "text"),
            Preset {
                origin: Origin::BuiltIn,
                ..user("d", "Claims built-in", "text")
            },
        ];
        sanitize(&mut list);
        let ids: Vec<_> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["a", "d"]);
        assert_eq!(list[1].origin, Origin::User, "only the table is built-in");
    }

    #[test]
    fn find_looks_at_built_ins_first_and_all_lists_them_first() {
        let stored = vec![user("user-1", "Mine", "p")];
        assert_eq!(find(&stored, "copy_words").unwrap().origin, Origin::BuiltIn);
        assert_eq!(find(&stored, "user-1").unwrap().name, "Mine");
        assert!(find(&stored, "gone").is_none());
        let all = all(&stored);
        assert_eq!(all.len(), BUILTIN.len() + 1);
        assert_eq!(all.last().unwrap().id, "user-1");
    }

    #[test]
    fn a_free_name_gets_a_number() {
        let stored = vec![user("a", "Copy words (2)", "x")];
        assert_eq!(free_name(&stored, "Mine"), "Mine");
        assert_eq!(free_name(&stored, "Copy words"), "Copy words (3)");
    }
}
