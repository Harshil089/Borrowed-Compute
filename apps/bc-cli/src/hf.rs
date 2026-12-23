//! Hugging Face links as a person copies them from the browser: a model's page, a folder
//! of it, or one file. Each becomes the address of a GGUF file the engine can read.

use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::Url;
use serde::{Deserialize, Serialize};

/// Quantizations the engine reads, in the order a page link picks them: 4 bits first, the
/// usual balance of size and quality.
const PREFERRED: [&str; 12] = ["Q4_K_M", "Q4_K_S", "Q5_K_M", "Q5_K_S", "Q4_0", "Q3_K_M", "Q3_K_L", "Q3_K_S", "Q6_K", "Q8_0", "BF16", "F16"];

#[derive(Debug, PartialEq)]
enum Link {
    /// Not on Hugging Face: used as it is.
    Other,
    /// A file's download address.
    File(String),
    /// A page or folder, to look for a file in. Parts stay percent-encoded.
    Folder { repo: String, revision: String, path: String },
}

#[derive(Deserialize)]
struct Entry {
    path: String,
}

fn download_url(repo: &str, revision: &str, path: &str) -> String {
    format!("https://huggingface.co/{repo}/resolve/{revision}/{}", first_part(path))
}

/// Where a split model's part number sits, and the number: `x-00002-of-00003.gguf` is part 2.
fn part_number(path: &str) -> Option<(usize, u32)> {
    let (head, _) = path.strip_suffix(".gguf")?.rsplit_once("-of-")?;
    let (base, digits) = head.rsplit_once('-')?;
    let number = digits.parse().ok()?;
    (digits.len() == 5).then_some((base.len() + 1, number))
}

/// The engine finds a split model's other files from its first one, so a link to any part
/// means the first.
fn first_part(path: &str) -> String {
    match part_number(path) {
        Some((at, _)) => format!("{}00001{}", &path[..at], &path[at + 5..]),
        None => path.to_string(),
    }
}

fn parse(link: &str) -> Result<Link> {
    let url = Url::parse(link).with_context(|| format!("{link:?} is not a web address"))?;
    if !matches!(url.host_str(), Some("huggingface.co" | "www.huggingface.co" | "hf.co")) {
        return Ok(Link::Other);
    }
    let parts: Vec<&str> = url.path_segments().into_iter().flatten().filter(|s| !s.is_empty()).collect();
    let (repo, rest) = match parts[..] {
        [owner, name, ref rest @ ..] if !matches!(owner, "datasets" | "spaces" | "collections" | "docs" | "blog" | "papers") => (format!("{owner}/{name}"), rest),
        _ => bail!("{link} is not a model's page; open the model on Hugging Face and copy that address"),
    };
    Ok(match rest {
        ["blob" | "resolve" | "raw", revision, path @ ..] if !path.is_empty() => {
            let path = path.join("/");
            if !path.to_ascii_lowercase().ends_with(".gguf") {
                bail!("{path} is not a .gguf file, the format the engine reads; paste the link of the model's page or of a .gguf file");
            }
            Link::File(download_url(&repo, revision, &path))
        }
        ["tree", revision, path @ ..] => Link::Folder { repo, revision: revision.to_string(), path: path.join("/") },
        // A file opened on the model's page keeps its name in the query.
        _ => match url.query_pairs().find(|(k, v)| k == "show_file_info" && v.to_ascii_lowercase().ends_with(".gguf")) {
            Some((_, file)) => Link::File(download_url(&repo, "main", &encode(&file))),
            None => Link::Folder { repo, revision: "main".into(), path: String::new() },
        },
    })
}

/// A file's path as it goes in an address.
fn encode(path: &str) -> String {
    let mut url = Url::parse("https://huggingface.co").expect("a fixed address");
    url.path_segments_mut().expect("https has a path").extend(path.split('/'));
    url.path().trim_start_matches('/').to_string()
}

/// Whether a file name names the quantization, as a whole word: `Q4_0` is not in
/// `Q4_0_4_4` or `IQ4_0`.
fn names(file: &str, quant: &str) -> bool {
    file.match_indices(quant).any(|(at, _)| {
        !file[..at].ends_with(|c: char| c.is_ascii_alphanumeric()) && !file[at + quant.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The file to run from a page's list. `None` when none can be told to be readable.
fn pick<'a>(files: &[&'a str]) -> Option<&'a str> {
    let base = |f: &str| f.rsplit('/').next().unwrap_or(f).to_ascii_uppercase();
    PREFERRED
        .iter()
        // Of several, the plainest name: publishers add words for their variants.
        .find_map(|q| files.iter().copied().filter(|f| names(&base(f), q)).min_by_key(|f| f.len()))
        .or(match files {
            [only] => Some(*only),
            _ => None,
        })
}

/// Files that hold a model: not the vision and calibration files published beside it, and
/// of a split one the first part only.
fn models(entries: &[Entry]) -> Vec<&str> {
    entries
        .iter()
        .map(|e| e.path.as_str())
        .filter(|p| {
            let name = p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
            name.ends_with(".gguf") && !name.contains("mmproj") && !name.contains("imatrix") && part_number(p).is_none_or(|(_, n)| n == 1)
        })
        .collect()
}

/// The GGUF file a link means. A link to anywhere else comes back unchanged.
pub async fn file_url(link: &str) -> Result<String> {
    let (repo, revision, path) = match parse(link)? {
        Link::Other => return Ok(link.to_string()),
        Link::File(url) => return Ok(url),
        Link::Folder { repo, revision, path } => (repo, revision, path),
    };
    let list = format!("https://huggingface.co/api/models/{repo}/tree/{revision}/{path}?recursive=true");
    let http = reqwest::Client::builder().user_agent("borrowed-compute").timeout(Duration::from_secs(20)).build()?;
    let resp = http.get(&list).send().await.context("asking Hugging Face for the model's files")?;
    if matches!(resp.status().as_u16(), 401 | 403 | 404) {
        bail!("Hugging Face shows no open model at {link}: check the link, or the model is private");
    }
    let entries: Vec<Entry> = resp.error_for_status()?.json().await.context("reading Hugging Face's list of files")?;
    let files = models(&entries);
    if files.is_empty() {
        bail!("{repo} has no .gguf files, the format the engine reads. Its GGUF versions are listed under Quantizations on its Hugging Face page; paste the link of one of those");
    }
    let file = pick(&files).with_context(|| format!("{repo} has {} .gguf files and none in a usual format; open one under Files and paste its link", files.len()))?;
    Ok(download_url(&repo, &revision, &encode(file)))
}

/// Models asked for in one search, and how many of them are shown. Many popular ones have
/// an architecture the engine does not run, so far more are asked for than shown.
const ASKED: usize = 100;
const SHOWN: usize = 20;
/// Bytes a weight takes in the 4-bit file a page link picks, its few larger layers included.
const BYTES_PER_WEIGHT: f64 = 0.61;

/// A model found by [`search`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    /// `owner/name`, the end of its page's address.
    pub id: String,
    /// Its weights in billions; 0 when Hugging Face does not say.
    pub billions: f64,
    /// About how large its 4-bit file is.
    pub gb: f64,
    pub downloads: u64,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    #[serde(default)]
    downloads: u64,
    /// `false`, or how access is given.
    #[serde(default)]
    gated: serde_json::Value,
    pipeline_tag: Option<String>,
    gguf: Option<Header>,
}

#[derive(Deserialize)]
struct Header {
    #[serde(default)]
    total: u64,
    #[serde(default)]
    architecture: String,
}

/// The models of a search that can run here: an architecture the engine reads, open to
/// anyone (lenders download without an account), and made for text.
fn runnable(listed: Vec<Listed>) -> Vec<Found> {
    let chats = |m: &Listed| {
        let name = m.id.to_ascii_lowercase();
        !name.contains("embed") && !name.contains("rerank") && !matches!(m.pipeline_tag.as_deref(), Some("feature-extraction" | "sentence-similarity" | "text-ranking"))
    };
    listed
        .into_iter()
        .filter(|m| matches!(m.gated, serde_json::Value::Bool(false) | serde_json::Value::Null) && chats(m))
        .filter_map(|m| {
            let header = m.gguf.filter(|h| bc_infer::model::ARCHITECTURES.contains(&h.architecture.as_str()))?;
            Some(Found { id: m.id, billions: header.total as f64 / 1e9, gb: header.total as f64 * BYTES_PER_WEIGHT / (1u64 << 30) as f64, downloads: m.downloads })
        })
        .take(SHOWN)
        .collect()
}

/// Models on Hugging Face whose name matches `query`, most downloaded first; with nothing
/// typed, the most downloaded of all.
pub async fn search(query: &str) -> Result<Vec<Found>> {
    let mut url = Url::parse("https://huggingface.co/api/models")?;
    url.query_pairs_mut()
        .append_pair("search", query.trim())
        .append_pair("filter", "gguf")
        .append_pair("sort", "downloads")
        .append_pair("direction", "-1")
        .append_pair("limit", &ASKED.to_string())
        .extend_pairs(["downloads", "gated", "pipeline_tag", "gguf"].map(|f| ("expand[]", f)));
    let http = reqwest::Client::builder().user_agent("borrowed-compute").timeout(Duration::from_secs(15)).build()?;
    let resp = http.get(url).send().await.context("searching Hugging Face")?;
    if resp.status().as_u16() == 429 {
        bail!("Hugging Face asks to wait a few minutes before searching again; a pasted link still works");
    }
    Ok(runnable(resp.error_for_status().context("searching Hugging Face")?.json().await.context("reading Hugging Face's list of models")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(link: &str) -> String {
        match parse(link).unwrap() {
            Link::File(url) => url,
            other => panic!("{link}: {other:?}"),
        }
    }

    #[test]
    fn a_link_to_a_file_becomes_its_download_address() {
        let want = "https://huggingface.co/o/m-GGUF/resolve/main/m-Q8_0.gguf";
        for link in [
            "https://huggingface.co/o/m-GGUF/blob/main/m-Q8_0.gguf",
            "https://huggingface.co/o/m-GGUF/resolve/main/m-Q8_0.gguf?download=true",
            "https://hf.co/o/m-GGUF/blob/main/m-Q8_0.gguf#x",
            "https://huggingface.co/o/m-GGUF?show_file_info=m-Q8_0.gguf",
        ] {
            assert_eq!(file(link), want);
        }
        // Any part of a split model means the first, and other revisions are kept.
        assert_eq!(file("https://huggingface.co/o/m/blob/v2/Q4/m-00003-of-00007.gguf"), "https://huggingface.co/o/m/resolve/v2/Q4/m-00001-of-00007.gguf");
        assert_eq!(file("https://huggingface.co/o/m?show_file_info=Q4%2Fm-00001-of-00002.gguf"), "https://huggingface.co/o/m/resolve/main/Q4/m-00001-of-00002.gguf");
    }

    #[test]
    fn pages_and_folders_are_searched_and_other_links_left_alone() {
        let folder = |path: &str| Link::Folder { repo: "o/m".into(), revision: "main".into(), path: path.into() };
        assert_eq!(parse("https://huggingface.co/o/m/").unwrap(), folder(""));
        assert_eq!(parse("https://huggingface.co/o/m/tree/main").unwrap(), folder(""));
        assert_eq!(parse("https://huggingface.co/o/m/tree/main/Q4").unwrap(), folder("Q4"));
        assert_eq!(parse("https://example.com/o/m.gguf").unwrap(), Link::Other);
        // A look-alike host is not Hugging Face.
        assert_eq!(parse("https://huggingface.co.example.com/o/m").unwrap(), Link::Other);
        assert!(parse("https://huggingface.co/o/m/blob/main/model.safetensors").is_err());
        assert!(parse("https://huggingface.co/datasets/o/m").is_err());
        assert!(parse("https://huggingface.co/o").is_err());
    }

    #[test]
    fn a_page_gives_its_plain_four_bit_file() {
        let list = |paths: &[&str]| paths.iter().map(|p| Entry { path: p.to_string() }).collect::<Vec<_>>();
        let page = list(&["README.md", "m-BF16.gguf", "m-IQ4_XS.gguf", "m-Q4_0.gguf", "m-UD-Q4_K_M.gguf", "m-Q4_K_M.gguf", "m-Q8_0.gguf", "mmproj-F16.gguf"]);
        assert_eq!(pick(&models(&page)), Some("m-Q4_K_M.gguf"));
        let lower = list(&["m-fp16.gguf", "m-q4_k_m.gguf"]);
        assert_eq!(pick(&models(&lower)), Some("m-q4_k_m.gguf"));
        let split = list(&["Q4_K_M/m-Q4_K_M-00002-of-00002.gguf", "Q4_K_M/m-Q4_K_M-00001-of-00002.gguf"]);
        assert_eq!(pick(&models(&split)), Some("Q4_K_M/m-Q4_K_M-00001-of-00002.gguf"));
        // Formats the engine cannot read are never guessed at, but a lone file is taken.
        assert_eq!(pick(&models(&list(&["m-IQ2_M.gguf", "m-Q4_0_4_4.gguf"]))), None);
        assert_eq!(pick(&models(&list(&["m.gguf", "mmproj-m.gguf"]))), Some("m.gguf"));
        assert!(models(&list(&["model.safetensors"])).is_empty());
    }

    #[test]
    fn a_search_lists_only_what_can_run() {
        let listed: Vec<Listed> = serde_json::from_value(serde_json::json!([
            { "id": "unsloth/Qwen4-35B-GGUF", "downloads": 9, "gated": false, "gguf": { "total": 56376690560u64, "architecture": "qwen4exp" } },
            { "id": "Qwen/Qwen3-8B-GGUF", "downloads": 8, "gated": false, "gguf": { "total": 8190735360u64, "architecture": "qwen3", "chat_template": "x" } },
            { "id": "Qwen/Qwen3-Embedding-8B-GGUF", "downloads": 7, "gated": false, "gguf": { "total": 1, "architecture": "qwen3" } },
            { "id": "meta/Llama-GGUF", "downloads": 6, "gated": "manual", "gguf": { "total": 1, "architecture": "llama" } },
            { "id": "someone/no-header", "downloads": 5, "gated": false },
        ]))
        .unwrap();
        let found = runnable(listed);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].id.as_str(), found[0].downloads), ("Qwen/Qwen3-8B-GGUF", 8));
        // Its Q4_K_M file is 4.68 GB.
        assert!((found[0].gb - 4.68).abs() < 0.1, "{}", found[0].gb);
    }

    /// Asks Hugging Face itself: `cargo test -p bc-cli --lib hugging_face_answers -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn hugging_face_answers_a_search() {
        for q in ["qwen3 8b", ""] {
            let found = search(q).await.unwrap();
            println!("{q:?}: {found:#?}");
            assert!(!found.is_empty());
        }
        assert!(search("zzzz no such model zzzz").await.unwrap().is_empty());
        // What the list gives is a link the engine's own path understands.
        assert!(file_url("https://huggingface.co/Qwen/Qwen3-8B-GGUF").await.unwrap().ends_with("Q4_K_M.gguf"));
    }
}
