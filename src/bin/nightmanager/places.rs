//! Place search over the GeoNames list made by build-aux/update-places.py.

use std::collections::HashMap;
use std::io::Read;
use std::ops::Range;
use std::path::PathBuf;

use unicode_normalization::UnicodeNormalization;

type Span = (u32, u32);

struct Place {
    name: Span,
    latitude: f32,
    longitude: f32,
    /// Index into `regions` for the first-level region and the country.
    region: Option<u32>,
    country: Option<u32>,
    population: u32,
}

/// Owners of alternate names: places first, then regions.
struct Alternate {
    owner: u32,
    lang: Span,
    name: Span,
}

pub struct Places {
    text: String,
    places: Vec<Place>,
    regions: Vec<Span>,
    /// Display names per owner in the user's language, when there is one.
    local: HashMap<u32, Span>,
    /// Normalized names, sorted, with the place they name.
    keys: Vec<(Span, u32)>,
    key_text: String,
}

pub struct Found {
    pub latitude: f64,
    pub longitude: f64,
    pub name: String,
    /// Region and country.
    pub area: String,
}

impl Found {
    pub fn label(&self) -> String {
        if self.area.is_empty() {
            self.name.clone()
        } else {
            format!("{}, {}", self.name, self.area)
        }
    }
}

pub fn data_path() -> PathBuf {
    let installed = PathBuf::from("/app/share/nightmanager/places.tsv.xz");
    if installed.exists() {
        installed
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/places.tsv.xz")
    }
}

/// Lowercase without accents, so "sao" finds "São Paulo".
pub fn normalize(s: &str) -> String {
    s.nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

impl Places {
    /// `langs` in order of preference, such as `["de", "en"]`; English uses
    /// the list's own names.
    pub fn load(path: &std::path::Path, langs: &[String]) -> std::io::Result<Places> {
        let mut text = String::with_capacity(32 << 20);
        xz2::read::XzDecoder::new(std::fs::File::open(path)?).read_to_string(&mut text)?;
        Ok(Places::parse(text, langs))
    }

    fn parse(text: String, langs: &[String]) -> Places {
        let span = |r: Range<usize>| (r.start as u32, r.end as u32);
        let mut places = Vec::new();
        let mut regions = Vec::new();
        let mut region_index: HashMap<&str, u32> = HashMap::new();
        let mut place_regions: Vec<&str> = Vec::new();
        let mut alternates = Vec::new();
        let mut section = "";
        let base = text.as_ptr() as usize;
        let offset = |s: &str| s.as_ptr() as usize - base;
        for line in text.lines() {
            if let Some(name) = line.strip_prefix('#') {
                section = name;
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            let field = |i: usize| fields[i];
            let range = |s: &str| span(offset(s)..offset(s) + s.len());
            match (section, fields.len()) {
                ("places", 5) => {
                    places.push(Place {
                        name: range(field(0)),
                        latitude: field(1).parse().unwrap_or(f32::NAN),
                        longitude: field(2).parse().unwrap_or(f32::NAN),
                        region: None,
                        country: None,
                        population: field(4).parse().unwrap_or(0),
                    });
                    place_regions.push(field(3));
                }
                ("regions", 2) => {
                    region_index.insert(field(0), regions.len() as u32);
                    regions.push(range(field(1)));
                }
                ("names", 3) => {
                    let owner = match field(0).parse::<u32>() {
                        Ok(i) => Some(i),
                        Err(_) => region_index.get(field(0)).map(|r| places.len() as u32 + r),
                    };
                    if let Some(owner) = owner {
                        alternates.push(Alternate {
                            owner,
                            lang: range(field(1)),
                            name: range(field(2)),
                        });
                    }
                }
                _ => {}
            }
        }
        for (place, key) in places.iter_mut().zip(&place_regions) {
            place.region = region_index.get(key).copied();
            place.country = key.split('.').next().and_then(|c| region_index.get(c)).copied();
        }

        let get = |s: Span| &text[s.0 as usize..s.1 as usize];
        let mut local = HashMap::new();
        let mut rank: HashMap<u32, usize> = HashMap::new();
        for alt in &alternates {
            let lang = get(alt.lang);
            if let Some(r) = langs.iter().position(|l| l == lang).filter(|_| lang != "en") {
                if rank.get(&alt.owner).is_none_or(|best| r < *best) {
                    rank.insert(alt.owner, r);
                    local.insert(alt.owner, alt.name);
                }
            }
        }

        let mut key_text = String::new();
        let mut keys = Vec::new();
        let names = places
            .iter()
            .enumerate()
            .map(|(i, p)| (i as u32, p.name))
            .chain(alternates.iter().filter(|a| (a.owner as usize) < places.len()).map(|a| (a.owner, a.name)));
        for (owner, name) in names {
            let start = key_text.len();
            key_text.push_str(&normalize(get(name)));
            keys.push(((start as u32, key_text.len() as u32), owner));
        }
        keys.sort_by(|a, b| key_text[a.0 .0 as usize..a.0 .1 as usize].cmp(&key_text[b.0 .0 as usize..b.0 .1 as usize]));
        keys.dedup_by(|a, b| a.1 == b.1 && key_text[a.0 .0 as usize..a.0 .1 as usize] == key_text[b.0 .0 as usize..b.0 .1 as usize]);

        // Only names that can be shown are kept; the rest was for searching.
        let mut shown = String::with_capacity(text.len() / 4);
        let mut keep = |s: Span| {
            let start = shown.len() as u32;
            shown.push_str(get(s));
            (start, shown.len() as u32)
        };
        for p in &mut places {
            p.name = keep(p.name);
        }
        for r in &mut regions {
            *r = keep(*r);
        }
        for s in local.values_mut() {
            *s = keep(*s);
        }
        drop(alternates);
        shown.shrink_to_fit();
        key_text.shrink_to_fit();
        Places {
            text: shown,
            places,
            regions,
            local,
            keys,
            key_text,
        }
    }

    fn get(&self, s: Span) -> &str {
        &self.text[s.0 as usize..s.1 as usize]
    }

    fn display(&self, owner: u32, own: Span) -> &str {
        self.get(self.local.get(&owner).copied().unwrap_or(own))
    }

    /// Places with a name starting with `query`, most populous first.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Found> {
        let query = normalize(query.trim());
        if query.is_empty() {
            return Vec::new();
        }
        let key = |s: Span| &self.key_text[s.0 as usize..s.1 as usize];
        let first = self.keys.partition_point(|(s, _)| key(*s) < query.as_str());
        let mut hits: Vec<u32> = (first..self.keys.len())
            .take_while(|&i| key(self.keys[i].0).starts_with(&query))
            .map(|i| self.keys[i].1)
            .collect();
        hits.sort_unstable();
        hits.dedup();
        hits.sort_by_key(|&i| std::cmp::Reverse(self.places[i as usize].population));
        hits.truncate(limit);
        let region_owner = |r: u32| self.places.len() as u32 + r;
        hits.into_iter()
            .map(|i| {
                let p = &self.places[i as usize];
                let name = self.display(i, p.name);
                let mut area: Vec<&str> = Vec::new();
                for r in [p.region, p.country].into_iter().flatten() {
                    let region = self.display(region_owner(r), self.regions[r as usize]);
                    if region != name && !area.contains(&region) {
                        area.push(region);
                    }
                }
                Found {
                    latitude: f64::from(p.latitude),
                    longitude: f64::from(p.longitude),
                    name: name.to_string(),
                    area: area.join(", "),
                }
            })
            .collect()
    }
}

/// The user's languages as GeoNames codes, most preferred first.
pub fn user_languages() -> Vec<String> {
    let mut out = Vec::new();
    for name in glib::language_names() {
        let code = name.split(['_', '.', '@']).next().unwrap_or_default().to_string();
        if code != "C" && !code.is_empty() && !out.contains(&code) {
            out.push(code);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: &str = "#places\n\
        São Paulo\t-23.5475\t-46.6361\tBR.27\t10021295\n\
        Springfield\t39.8017\t-89.6437\tUS.IL\t116565\n\
        Springfield\t37.2153\t-93.2982\tUS.MO\t166810\n\
        Munich\t48.1374\t11.5755\tDE.02\t1260391\n\
        #regions\n\
        BR\tBrazil\n\
        BR.27\tSão Paulo\n\
        DE\tGermany\n\
        DE.02\tBavaria\n\
        US\tUnited States\n\
        US.IL\tIllinois\n\
        US.MO\tMissouri\n\
        #names\n\
        3\tde\tMünchen\n\
        3\tru\tМюнхен\n\
        DE\tde\tDeutschland\n\
        DE.02\tde\tBayern\n\
        US\ten\tUnited States of America\n";

    fn places(langs: &[&str]) -> Places {
        Places::parse(DATA.into(), &langs.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn finds_without_accents_and_by_prefix() {
        let found = places(&["en"]).search("sao p", 10);
        assert_eq!(found[0].label(), "São Paulo, Brazil");
        assert!((found[0].latitude + 23.5475).abs() < 1e-3);
    }

    #[test]
    fn most_populous_first_and_regions_tell_apart() {
        let labels: Vec<_> = places(&["en"]).search("Springfield", 10).into_iter().map(|f| f.label()).collect();
        assert_eq!(labels, ["Springfield, Missouri, United States", "Springfield, Illinois, United States"]);
    }

    #[test]
    fn any_language_finds_and_the_users_names() {
        assert_eq!(places(&["en"]).search("мюн", 10)[0].label(), "Munich, Bavaria, Germany");
        assert_eq!(places(&["de", "en"]).search("munich", 10)[0].label(), "München, Bayern, Deutschland");
    }

    #[test]
    fn nothing_for_empty_or_unknown() {
        assert!(places(&["en"]).search("  ", 10).is_empty());
        assert!(places(&["en"]).search("zzz", 10).is_empty());
    }

    #[test]
    fn real_data_finds_bentonville() {
        let path = data_path();
        if !path.exists() {
            return;
        }
        let places = Places::load(&path, &["en".into()]).unwrap();
        let found = places.search("bentonv", 5);
        assert_eq!(found[0].label(), "Bentonville, Arkansas, United States");
        assert!((found[0].latitude - 36.3728).abs() < 1e-3 && (found[0].longitude + 94.2088).abs() < 1e-3);
    }
}
