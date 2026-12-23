//! Several people with one name. A search for "Rahul Mehta" gives a company's officer, a
//! lecturer and an investor, and a small model shown all of it writes one person who is all
//! three. So code sorts the results by person first, and the model then describes each one
//! from that person's pages alone (`Agent::apart`): it cannot mix what it never sees together.
//!
//! Pages about one person share words ("actor", "Bollywood"); pages about two share next to
//! none. On 19 names searched on 2026-12-24 that told them apart but for a page in another
//! language or a very short one, so an odd page out is said to be *maybe* someone else.
//! Two profiles on one site are two people whatever words they share.

use std::collections::BTreeSet;

use super::memory::words;

/// Words two pages must share to be about one person.
const SHARED: usize = 2;
/// Fewer words than this say too little to tell who a page is about.
const TOO_LITTLE: usize = 5;
/// Words to each side of a name that say who a passing mention means.
const AROUND: usize = 8;
/// People described at most.
const PEOPLE: usize = 4;

/// Words on any profile or biography, which say nothing of whose it is.
const COMMON: &[&str] = &[
    "new", "first", "name", "last", "title", "company", "profile", "linkedin", "wikipedia", "britannica", "biography", "bio", "fact", "facts", "news", "home", "page", "view",
    "contact", "info", "experience", "education", "degree", "bachelor", "academic", "qualification", "job", "jobs", "count", "connection", "connections", "follower", "followers",
    "location", "country", "iso", "locality", "area", "headline", "type", "full", "time", "employment", "official", "website", "com", "www", "https", "http", "read", "other",
    "others", "born", "year", "years", "people", "person", "life", "known", "best", "including", "during", "before", "between", "see", "may", "many", "most", "such", "only", "use",
    "used", "using", "work", "works", "working", "worked", "two", "his", "she", "into", "over", "their", "been", "being", "because", "both", "each", "same", "inferred", "services",
];

/// A search result: `- title`, address and passage, with the page's own text once opened.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub text: String,
}

#[derive(Debug, PartialEq)]
pub struct Split {
    /// The results about each person, the first result's first.
    pub people: Vec<Vec<usize>>,
    /// Results that name someone no other result says more about.
    pub loose: Vec<usize>,
    /// One person most results are about: the question surely means them.
    pub main: bool,
    /// Two profiles on one site: different people for certain.
    pub certain: bool,
}

/// `web_search`'s answer, read back.
pub fn hits(found: &str) -> Vec<Hit> {
    let mut out: Vec<Hit> = Vec::new();
    for line in found.lines() {
        if let Some(title) = line.strip_prefix("- ") {
            out.push(Hit { title: title.trim().into(), ..Hit::default() });
        } else if let Some(hit) = out.last_mut() {
            let line = line.trim();
            if hit.url.is_empty() && line.starts_with("https://") {
                hit.url = line.into();
            } else {
                hit.text.push_str(line);
                hit.text.push('\n');
            }
        }
    }
    out
}

/// Whose profile an address is, on a site where a profile is one person's.
fn profile(url: &str) -> Option<(&'static str, String)> {
    let url = reqwest::Url::parse(url).ok()?;
    let host = url.host_str()?;
    let path: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    let on = |site: &str| host == site || host.ends_with(&format!(".{site}"));
    let (site, id) = match path[..] {
        ["in", id, ..] if on("linkedin.com") => ("linkedin", id),
        ["name", id, ..] if on("imdb.com") => ("imdb", id),
        ["profile", id, ..] if on("researchgate.net") => ("researchgate", id),
        [id] if on("orcid.org") => ("orcid", id),
        [id] if on("github.com") => ("github", id),
        [id] if on("x.com") || on("twitter.com") => ("x", id),
        [id] if on("instagram.com") => ("instagram", id),
        [id] if on("facebook.com") => ("facebook", id),
        _ => return None,
    };
    Some((site, id.to_lowercase()))
}

/// The words of a text that say who it is about.
fn telling(text: &str, name: &[String]) -> BTreeSet<String> {
    words(text).into_iter().filter(|w| w.len() >= 3 && !w.bytes().all(|b| b.is_ascii_digit()) && !COMMON.contains(&w.as_str()) && !name.contains(w)).collect()
}

fn has_name(text: &str, name: &[String]) -> bool {
    let text = text.to_lowercase();
    name.iter().all(|n| text.contains(n.as_str()))
}

/// The words around the name where a page mentions it in passing.
fn beside(text: &str, name: &[String]) -> Option<String> {
    let all: Vec<&str> = text.split_whitespace().collect();
    let at = (0..all.len()).find(|&i| has_name(&all[i..(i + name.len()).min(all.len())].join(" "), name))?;
    Some(all[at.saturating_sub(AROUND)..(at + name.len() + AROUND).min(all.len())].join(" "))
}

/// Sorts the results for `name` by person. `None` when they are about one, or when too
/// little says otherwise. With `sure`, only profiles on one site count as different people:
/// for questions that may not be about a person at all.
pub fn split(name: &[String], hits: &[Hit], sure: bool) -> Option<Split> {
    if name.len() < 2 {
        return None;
    }
    let told: Vec<BTreeSet<String>> = hits.iter().map(|h| telling(&format!("{} {}", h.title, h.text), name)).collect();
    let about: Vec<usize> = (0..hits.len()).filter(|&i| has_name(&hits[i].title, name) && told[i].len() >= TOO_LITTLE).collect();
    let rivals = |a: &[usize], b: &[usize]| {
        a.iter().any(|&i| b.iter().any(|&j| matches!((profile(&hits[i].url), profile(&hits[j].url)), (Some(p), Some(q)) if p.0 == q.0 && p.1 != q.1)))
    };
    let mut people: Vec<Vec<usize>> = about.iter().map(|&i| vec![i]).collect();
    // The likeliest pairs first, so a weak link never keeps two sure ones apart.
    let mut pairs: Vec<(usize, usize, usize)> = about.iter().enumerate().flat_map(|(n, &i)| about[n + 1..].iter().map(move |&j| (i, j))).map(|(i, j)| (told[i].intersection(&told[j]).count(), i, j)).filter(|p| p.0 >= SHARED).collect();
    pairs.sort_by(|a, b| b.0.cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    for (_, i, j) in pairs {
        let find = |x: usize| people.iter().position(|p| p.contains(&x)).expect("every page is someone's");
        let (a, b) = (find(i), find(j));
        if a != b && !rivals(&people[a], &people[b]) {
            let from = people.remove(a.max(b));
            people[a.min(b)].extend(from);
        }
    }
    let certain = people.iter().enumerate().any(|(n, a)| people[n + 1..].iter().any(|b| rivals(a, b)));
    if people.len() < 2 || (sure && !certain) {
        return None;
    }
    let mut loose = Vec::new();
    // Pages that only mention the name go to the person their words around it fit.
    for i in (0..hits.len()).filter(|i| !about.contains(i)) {
        let Some(near) = beside(&hits[i].text, name) else { continue };
        let near = telling(&near, name);
        let fit: Vec<usize> = (0..people.len()).filter(|&p| people[p].iter().flat_map(|&j| &told[j]).collect::<BTreeSet<_>>().iter().filter(|w| near.contains(**w)).count() >= SHARED).collect();
        match fit[..] {
            [p] => people[p].push(i),
            _ => loose.push(i),
        }
    }
    let sizes = |p: &Vec<usize>| p.iter().filter(|i| about.contains(i)).count();
    let main = !certain && people.iter().any(|p| sizes(p) >= 3 && sizes(p) * 2 > about.len());
    if main {
        let at = people.iter().position(|p| sizes(p) * 2 > about.len()).expect("just found");
        let who = people.remove(at);
        people.insert(0, who);
    }
    for p in people.iter_mut() {
        p.sort_unstable();
    }
    if people.len() > PEOPLE {
        loose.extend(people.split_off(PEOPLE).into_iter().flatten());
    }
    loose.sort_unstable();
    Some(Split { people, loose, main, certain })
}

/// The pages worth opening: the first of each person, or two of the main one.
pub fn to_open(split: &Split, hits: &[Hit], max: usize) -> Vec<String> {
    let firsts: Vec<usize> = if split.main { split.people[0].iter().copied().take(max).collect() } else { split.people.iter().map(|p| p[0]).take(max).collect() };
    firsts.into_iter().map(|i| hits[i].url.clone()).filter(|u| !u.is_empty()).collect()
}

/// "Rahul Mehta" from a question's lowercase words.
pub fn shown(name: &[String]) -> String {
    let cap = |w: &String| w.chars().next().map_or(String::new(), |c| c.to_uppercase().collect::<String>() + &w[c.len_utf8()..]);
    name.iter().map(cap).collect::<Vec<_>>().join(" ")
}

/// Where a result is, for a list: its title and address.
fn source(hit: &Hit) -> String {
    format!("{}: {}", super::format::clip(&hit.title, 80), hit.url)
}

/// The answer from each person's own description, in the order of `split.people`.
pub fn answer(name: &str, split: &Split, hits: &[Hit], told: &[String]) -> String {
    let list = |of: &mut dyn Iterator<Item = usize>| of.map(|i| format!("\n- {}", source(&hits[i]))).collect::<String>();
    if split.main {
        let mut others = split.people[1..].iter().flatten().chain(&split.loose).copied();
        return format!("{}\n\nOther results with this name may be about someone else:{}", told[0].trim(), list(&mut others));
    }
    let seem = if split.certain { "The results are about" } else { "The results seem to be about" };
    let mut out = format!("{seem} {} different people called **{name}**:\n", split.people.len());
    for (n, (p, text)) in split.people.iter().zip(told).enumerate() {
        out.push_str(&format!("\n{}. {} ({})", n + 1, text.trim(), hits[p[0]].url));
    }
    if !split.loose.is_empty() {
        out.push_str(&format!("\n\nAlso mentioned; the results do not say whether it is one of them:{}", list(&mut split.loose.iter().copied())));
    }
    out + "\n\nWhich one do you mean?"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(title: &str, url: &str, text: &str) -> Hit {
        Hit { title: title.into(), url: format!("https://{url}"), text: text.into() }
    }

    fn name(n: &str) -> Vec<String> {
        n.split(' ').map(String::from).collect()
    }

    #[test]
    fn two_profiles_on_one_site_are_two_people_and_mentions_go_where_they_fit() {
        // The shape of a real answer that made one person of three.
        let hits = [
            hit("Asha Rao", "linkedin.com/in/asha-rao-1", "Academic Qualification: Bachelor Degree Location: London, Ontario, Canada Company Name: Cosmos Advertising Title: Copywriter"),
            hit("Asha Rao - Certified Security Analyst", "in.linkedin.com/in/asha-rao-2/", "Company Name: Northwind Health Title: Cybersecurity Intern Locality: Pune Bachelor Degree Canada Ontario"),
            hit("Alumni - Institute of Media", "example.org/alumni", "News Anchor Ravi Shah Gujarat Government Content writer Asha Rao The Hanker Media Vishal Bharaj Training Manager"),
            hit("People by \"A\"", "theorg.com/a", "Hana Colak at Sophie Asha Rao at Northwind Health Haifa Zaher at The School"),
        ];
        let s = split(&name("asha rao"), &hits, true).unwrap();
        assert_eq!(s, Split { people: vec![vec![0], vec![1, 3]], loose: vec![2], main: false, certain: true });
        assert_eq!(to_open(&s, &hits, 3), ["https://linkedin.com/in/asha-rao-1", "https://in.linkedin.com/in/asha-rao-2/"]);
        let a = answer("Asha Rao", &s, &hits, &["Asha Rao is a copywriter.".into(), "Asha Rao is a security intern.".into()]);
        assert!(a.starts_with("The results are about 2 different people called **Asha Rao**:\n\n1. Asha Rao is a copywriter. (https://linkedin.com/in/asha-rao-1)\n2. "), "{a}");
        assert!(a.contains("do not say whether it is one of them:\n- Alumni - Institute of Media: https://example.org/alumni") && a.ends_with("Which one do you mean?"), "{a}");
    }

    #[test]
    fn one_famous_person_stays_one_and_a_namesake_is_set_apart() {
        let novelist = |site: &str, more: &str| hit("David Mitchell", site, &format!("English novelist who wrote Cloud Atlas and Ghostwritten. {more}"));
        let same = [novelist("a.com", "Born in Southport"), novelist("b.com", "Booker Prize shortlist"), novelist("c.com", "Lives in Ireland")];
        assert_eq!(split(&name("david mitchell"), &same, false), None);
        let mut both = same.to_vec();
        both.insert(1, hit("David Mitchell - Comedy", "bbc.co.uk/d", "Comedian and actor in Peep Show with Robert Webb, panel show regular"));
        let s = split(&name("david mitchell"), &both, false).unwrap();
        assert_eq!((s.people.clone(), s.main, s.certain), (vec![vec![0, 2, 3], vec![1]], true, false));
        let a = answer("David Mitchell", &s, &both, &["He is an English novelist.".into()]);
        assert_eq!(a, "He is an English novelist.\n\nOther results with this name may be about someone else:\n- David Mitchell - Comedy: https://bbc.co.uk/d");
        // Not a question about a person: words alone do not split it.
        assert_eq!(split(&name("david mitchell"), &both, true), None);
        assert_eq!(split(&name("mercury"), &both, false), None);
    }

    #[test]
    fn search_results_read_back() {
        let found = "Web:\n- One (2026-01-02)\n  https://a.com/x\n  First passage.\n- Two\n  https://b.com\n  Second.";
        assert_eq!(hits(found), [hit("One (2026-01-02)", "a.com/x", "First passage.\n"), hit("Two", "b.com", "Second.\n")]);
        assert!(hits("No results mention \"x\".").is_empty());
    }

    /// How real results are sorted: `BC_NAMES=<file of "@@ who <name>" and results> cargo
    /// test -p bc-cli --lib real_names -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_names() {
        for block in std::fs::read_to_string(std::env::var("BC_NAMES").unwrap()).unwrap().split("@@ who ").skip(1) {
            let (q, found) = block.split_once('\n').unwrap();
            let hits = hits(found);
            let s = split(&q.split(' ').filter(|w| !["software", "engineer"].contains(w)).map(String::from).collect::<Vec<_>>(), &hits, false);
            println!("{q}: {}", s.map_or("one".into(), |s| format!("{:?} loose {:?} main {} certain {}", s.people, s.loose, s.main, s.certain)));
        }
    }
}
