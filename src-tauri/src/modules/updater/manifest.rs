//! The component manifest (`components/manifest.json`, docs/TECH-CHECK.md
//! T11): format, validation, replay protection and the optional minisign
//! signature. Pure, no I/O.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

pub const SCHEMA: u32 = 1;
/// The manifest this build ships with. It is trusted: it is inside the exe.
pub const EMBEDDED: &str = include_str!("../../../../components/manifest.json");

/// minisign public key for remote manifests. `None` until the owner creates the
/// key pair (docs/ARCHITECTURE.md, updater). Without it a remote manifest is
/// accepted over HTTPS only and every file is still pinned by sha256.
pub const PUBLIC_KEY: Option<&str> = None;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    /// Raised with every published change. An older one is a replay.
    pub sequence: u64,
    pub components: Vec<Component>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Component {
    pub id: String,
    pub title: String,
    pub version: String,
    /// An installed version below this must be replaced before it is used.
    pub min_safe_version: String,
    /// False: listed but not published yet (no download URL that works).
    #[serde(default = "yes")]
    pub available: bool,
    /// `always`, `module:<name>` (needed while that module is enabled) or
    /// `opt_in` (only when the user picked it).
    pub when: String,
    #[serde(default)]
    pub requires: Requires,
    pub files: Vec<FileRef>,
    /// Files that must exist after unpacking (size and sha256 checked).
    #[serde(default)]
    pub contents: Vec<Content>,
    /// Settings this component fills when it becomes active. `path` is
    /// relative to the version folder; empty means the folder itself.
    #[serde(default)]
    pub provides: Vec<Provide>,
    pub selftest: SelfTest,
    /// Text shown for an opt-in offer (CUDA, docs/TECH-CHECK.md).
    #[serde(default)]
    pub offer: Option<String>,
    /// Weekly upstream check in CI (tools/ci/components-check.mjs).
    #[serde(default)]
    pub upstream: Option<serde_json::Value>,
    /// One of several models for the setting it provides (the Engine
    /// section's picker); the first one in the manifest is the default.
    #[serde(default)]
    pub choice: Option<Choice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub name: String,
    #[serde(default)]
    pub note: Option<String>,
}

impl Component {
    /// The setting a model choice fills; `None` for anything else.
    pub fn group(&self) -> Option<&str> {
        self.choice.as_ref()?;
        self.provides.first().map(|p| p.setting.as_str())
    }
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Requires {
    /// A Vulkan loader must be present (`vulkan-1.dll`).
    #[serde(default)]
    pub vulkan: bool,
    /// `nvidia`, `amd` or `intel`; empty = any.
    #[serde(default)]
    pub gpu_vendor: Option<String>,
    /// Lowest driver version, e.g. "580" (NVIDIA numbering).
    #[serde(default)]
    pub min_driver: Option<String>,
    /// Lowest CUDA compute capability, e.g. "7.5".
    #[serde(default)]
    pub min_compute_capability: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileRef {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    /// `zip` (unpack into the version folder) or `copy` (keep as `name`).
    pub unpack: String,
    /// Target file name for `copy`.
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Content {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Provide {
    /// Settings path, dots for nesting: `engine_dir`, `modules.refinement.model_path`.
    pub setting: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SelfTest {
    /// The downloaded file has its pinned size and hash (already checked).
    File,
    /// Start `exe` with the model from `model_setting`, transcribe 1 s of silence.
    WhisperServer { exe: String, model_setting: String },
    /// Start `exe` with the model from `model_setting`, wait for `/health`.
    LlamaServer { exe: String, model_setting: String },
}

/// Where a manifest came from. Dev sources may use `file://` and local http.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Embedded,
    Remote,
    Dev,
}

pub fn parse(text: &str, source: Source) -> Result<Manifest, String> {
    let m: Manifest = serde_json::from_str(text).map_err(|e| format!("manifest: {e}"))?;
    validate(&m, source)?;
    Ok(m)
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A name inside the version folder: no separators, no `..`, no drive.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !name.ends_with([' ', '.'])
}

fn url_allowed(url: &str, source: Source) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    source == Source::Dev && super::fetch::url_ok(url)
}

pub fn validate(m: &Manifest, source: Source) -> Result<(), String> {
    if m.schema != SCHEMA {
        return Err(format!("manifest: schema {} is not supported", m.schema));
    }
    let mut ids = std::collections::HashSet::new();
    for c in &m.components {
        let bad = |what: &str| Err(format!("manifest: component '{}': {what}", c.id));
        if !safe_name(&c.id) || !ids.insert(c.id.as_str()) {
            return bad("missing, unsafe or duplicate id");
        }
        if !safe_name(&c.version) {
            return bad("unsafe version");
        }
        if compare_versions(&c.version, &c.min_safe_version) == Ordering::Less {
            return bad("version is below its own min_safe_version");
        }
        if !(c.when == "always" || c.when == "opt_in" || c.when.starts_with("module:")) {
            return bad("unknown `when`");
        }
        if c.files.is_empty() {
            return bad("no files");
        }
        for f in &c.files {
            if !is_sha256(&f.sha256) || f.size == 0 {
                return bad("file without a lowercase sha256 or size");
            }
            if c.available && !url_allowed(&f.url, source) {
                return bad("download URL must be https");
            }
            match (f.unpack.as_str(), &f.name) {
                ("zip", _) => {}
                ("copy", Some(n)) if safe_name(n) => {}
                _ => return bad("unpack must be `zip` or `copy` with a safe name"),
            }
        }
        for x in &c.contents {
            if !safe_name(&x.name) || !is_sha256(&x.sha256) {
                return bad("content entry with an unsafe name or bad sha256");
            }
        }
        if let SelfTest::WhisperServer { exe, .. } | SelfTest::LlamaServer { exe, .. } = &c.selftest
        {
            if !safe_name(exe) {
                return bad("self-test exe must be a file name inside the component");
            }
        }
        if c.choice.is_some() && c.provides.len() != 1 {
            return bad("a model choice must provide exactly one setting");
        }
        for p in &c.provides {
            if p.setting.is_empty() || (!p.path.is_empty() && !safe_name(&p.path)) {
                return bad("bad `provides` entry");
            }
        }
    }
    Ok(())
}

/// Replay protection: a remote manifest must not be older than the one in
/// the exe or the newest one this machine has already accepted.
pub fn check_sequence(candidate: u64, embedded: u64, last_seen: u64) -> Result<(), String> {
    let floor = embedded.max(last_seen);
    if candidate < floor {
        return Err(format!(
            "manifest sequence {candidate} is older than {floor}; ignored (possible replay)"
        ));
    }
    Ok(())
}

/// Verify a minisign signature over the manifest bytes.
pub fn verify_signature(key_b64: &str, manifest: &[u8], signature: &str) -> Result<(), String> {
    let key = minisign_verify::PublicKey::from_base64(key_b64)
        .map_err(|e| format!("manifest key: {e}"))?;
    let sig = minisign_verify::Signature::decode(signature)
        .map_err(|e| format!("manifest signature: {e}"))?;
    // Legacy (not prehashed) Ed25519 is still Ed25519; minisign 0.10+ prehashes.
    key.verify(manifest, &sig, true)
        .map_err(|e| format!("manifest signature does not match: {e}"))
}

/// Natural order: digit runs compare as numbers (1.9.5 < 1.10.0, b9 < b12569).
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    fn parts(s: &str) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        let mut split = true;
        for ch in s.chars() {
            if !ch.is_alphanumeric() {
                split = true;
                continue;
            }
            let digit = ch.is_ascii_digit();
            match out.last_mut() {
                Some((d, run)) if !split && *d == digit => run.push(ch),
                _ => out.push((digit, ch.to_string())),
            }
            split = false;
        }
        out
    }
    let (pa, pb) = (parts(a), parts(b));
    for (x, y) in pa.iter().zip(&pb) {
        let o = match (x.0, y.0) {
            (true, true) => {
                let (tx, ty) = (x.1.trim_start_matches('0'), y.1.trim_start_matches('0'));
                tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty))
            }
            _ => x.1.cmp(&y.1),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    pa.len().cmp(&pb.len())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub fn component(id: &str, version: &str, url: &str, size: u64, sha: &str) -> Component {
        Component {
            id: id.into(),
            title: id.into(),
            version: version.into(),
            min_safe_version: "0".into(),
            available: true,
            when: "always".into(),
            requires: Requires::default(),
            files: vec![FileRef {
                url: url.into(),
                size,
                sha256: sha.into(),
                unpack: "copy".into(),
                name: Some("model.bin".into()),
            }],
            contents: vec![],
            provides: vec![],
            selftest: SelfTest::File,
            offer: None,
            upstream: None,
            choice: None,
        }
    }

    #[test]
    fn embedded_manifest_is_valid() {
        let m = parse(EMBEDDED, Source::Embedded).expect("components/manifest.json");
        assert!(m.sequence >= 1);
        let ids: Vec<_> = m.components.iter().map(|c| c.id.as_str()).collect();
        for id in [
            "whisper-model-large-v3-turbo",
            "whisper-vulkan",
            "whisper-cuda",
            "refine-model-qwen3.5-4b",
            "llama-server-vulkan",
        ] {
            assert!(ids.contains(&id), "{id} missing");
        }
        let cuda = m
            .components
            .iter()
            .find(|c| c.id == "whisper-cuda")
            .unwrap();
        assert!(!cuda.available && cuda.when == "opt_in");
        assert_eq!(cuda.requires.min_compute_capability.as_deref(), Some("7.5"));
        // Models come before the engines that need them in their self-test.
        let pos = |id: &str| ids.iter().position(|x| *x == id).unwrap();
        assert!(pos("whisper-model-large-v3-turbo") < pos("whisper-vulkan"));
        assert!(pos("refine-model-qwen3.5-4b") < pos("llama-server-vulkan"));
    }

    fn manifest_json(c: serde_json::Value) -> String {
        json!({"schema": 1, "sequence": 3, "components": [c]}).to_string()
    }

    fn good() -> serde_json::Value {
        serde_json::to_value(component(
            "m",
            "1.0",
            "https://example.org/m.bin",
            5,
            &"a".repeat(64),
        ))
        .unwrap()
    }

    #[test]
    fn validation_rejects_bad_entries() {
        assert!(parse(&manifest_json(good()), Source::Remote).is_ok());
        let cases: Vec<(&str, serde_json::Value)> = vec![
            ("id", json!("../x")),
            ("version", json!("1/2")),
            ("when", json!("sometimes")),
            ("min_safe_version", json!("2.0")),
        ];
        for (field, value) in cases {
            let mut c = good();
            c[field] = value;
            assert!(parse(&manifest_json(c), Source::Remote).is_err(), "{field}");
        }
        let mut c = good();
        c["files"][0]["sha256"] = json!("ABC");
        assert!(parse(&manifest_json(c), Source::Remote).is_err());
        let mut c = good();
        c["files"][0]["name"] = json!("..\\evil.dll");
        assert!(parse(&manifest_json(c), Source::Remote).is_err());
        let mut c = good();
        c["selftest"] = json!({"kind": "whisper_server", "exe": "../../evil.exe", "model_setting": "model_path"});
        assert!(
            parse(&manifest_json(c), Source::Remote).is_err(),
            "exe outside"
        );
        let mut c = good();
        c["files"][0]["url"] = json!("http://example.org/m.bin");
        assert!(
            parse(&manifest_json(c), Source::Remote).is_err(),
            "plain http"
        );
        let mut c = good();
        c["files"][0]["url"] = json!("file:///C:/x/m.bin");
        assert!(parse(&manifest_json(c.clone()), Source::Remote).is_err());
        // A dev manifest may use file:// only in a dev build.
        assert_eq!(
            parse(&manifest_json(c.clone()), Source::Dev).is_ok(),
            cfg!(feature = "dev-paths")
        );
        // An unavailable entry may carry a placeholder URL.
        c["available"] = json!(false);
        assert!(parse(&manifest_json(c), Source::Remote).is_ok());
        let two = json!({"schema": 1, "sequence": 1, "components": [good(), good()]});
        assert!(
            parse(&two.to_string(), Source::Remote).is_err(),
            "duplicate id"
        );
        let schema = json!({"schema": 2, "sequence": 1, "components": []});
        assert!(parse(&schema.to_string(), Source::Remote).is_err());
    }

    /// The model catalog is the manifest: every entry is pinned by size and
    /// sha256 like any component, the defaults come first in their group.
    #[test]
    fn model_choices_are_pinned_and_grouped() {
        let m = parse(EMBEDDED, Source::Embedded).unwrap();
        let group = |key: &str| -> Vec<&str> {
            let g = m.components.iter().filter(|c| c.group() == Some(key));
            g.map(|c| c.id.as_str()).collect()
        };
        assert_eq!(group("model_path")[0], "whisper-model-large-v3-turbo");
        assert_eq!(
            group("modules.refinement.model_path")[0],
            "refine-model-qwen3.5-4b"
        );
        assert!(group("model_path").len() >= 2);
        let mut c = good();
        c["choice"] = json!({"name": "M"});
        c["provides"] = json!([{"setting": "model_path", "path": "model.bin"}]);
        assert!(parse(&manifest_json(c.clone()), Source::Embedded).is_ok());
        for sha in [json!(""), json!(null)] {
            let mut bad = c.clone();
            bad["files"][0]["sha256"] = sha;
            assert!(parse(&manifest_json(bad), Source::Embedded).is_err());
        }
        let mut bad = c.clone();
        bad["files"][0].as_object_mut().unwrap().remove("sha256");
        assert!(
            parse(&manifest_json(bad), Source::Embedded).is_err(),
            "no hash"
        );
        c["provides"] = json!([]);
        assert!(
            parse(&manifest_json(c), Source::Embedded).is_err(),
            "no setting"
        );
    }

    #[test]
    fn replay_is_rejected() {
        assert!(check_sequence(5, 3, 4).is_ok());
        assert!(
            check_sequence(4, 3, 4).is_ok(),
            "same sequence again is fine"
        );
        assert!(check_sequence(3, 3, 4).unwrap_err().contains("replay"));
        assert!(check_sequence(2, 3, 0).is_err(), "older than the exe");
    }

    #[test]
    fn natural_version_order() {
        use Ordering::*;
        assert_eq!(compare_versions("1.9.5", "1.10.0"), Less);
        assert_eq!(compare_versions("b12569", "b9999"), Greater);
        assert_eq!(compare_versions("1.9.5", "1.9.5"), Equal);
        assert_eq!(compare_versions("1.9", "1.9.1"), Less);
        assert_eq!(
            compare_versions("560.94", "580"),
            Less,
            "dots split numbers"
        );
        assert_eq!(compare_versions("621.24", "580"), Greater);
        assert_eq!(compare_versions("2026-11-21", "2026-11-03"), Greater);
        assert_eq!(
            compare_versions("v1.9.05", "1.9.5"),
            Greater,
            "prefix counts"
        );
    }

    #[test]
    fn signature_check_uses_minisign() {
        // Test vector of the minisign-verify crate (no key pair of ours exists).
        let key = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        let sig = "untrusted comment: signature from minisign secret key\nRWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=\ntrusted comment: timestamp:1555779966\tfile:test\nQtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==";
        assert!(verify_signature(key, b"test", sig).is_ok());
        assert!(verify_signature(key, b"Test", sig).is_err());
        assert!(verify_signature(key, b"test", "garbage").is_err());
    }
}
