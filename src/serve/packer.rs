//! Dean Edwards / P.A.C.K.E.R. unpacker (parity with npm `unpacker`).

use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PackerError {
    #[error("could not parse p.a.c.k.e.r data (unexpected structure)")]
    Structure,
    #[error("malformed p.a.c.k.e.r. symtab (count mismatch)")]
    Symtab,
    #[error("unsupported p.a.c.k.e.r. radix {0}")]
    Radix(u32),
}

static JUICE1: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"}\('(.*)', *(\d+|\[\]), *(\d+), *'(.*)'\.split\('\|'\), *(\d+), *(.*)\)\)")
        .expect("juice1")
});
static JUICE2: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"}\('(.*)', *(\d+|\[\]), *(\d+), *'(.*)'\.split\('\|'\)").expect("juice2")
});
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\w+\b").expect("word"));

#[allow(dead_code)]
pub fn detect(source: &str) -> bool {
    source.replace(' ', "").starts_with("eval(function(p,a,c,k,e,")
}

pub fn unpack(source: &str) -> Result<String, PackerError> {
    let (payload, symtab, radix, count) = filter_args(source)?;
    if count != symtab.len() {
        return Err(PackerError::Symtab);
    }
    let unbase = Unbaser::new(radix)?;

    let out = WORD.replace_all(&payload, |caps: &regex::Captures| {
        let word = &caps[0];
        let idx = if radix == 1 {
            word.parse::<usize>().ok()
        } else {
            unbase.unbase(word).ok()
        };
        match idx.and_then(|i| symtab.get(i)) {
            Some(s) if !s.is_empty() => s.clone(),
            _ => word.to_string(),
        }
    });

    Ok(out.into_owned())
}

fn filter_args(source: &str) -> Result<(String, Vec<String>, u32, usize), PackerError> {
    for re in [&*JUICE1, &*JUICE2] {
        if let Some(caps) = re.captures(source) {
            let payload = unescape_js_string(&caps[1]);
            let radix_raw = &caps[2];
            let radix: u32 = if radix_raw == "[]" {
                62
            } else {
                radix_raw.parse().map_err(|_| PackerError::Structure)?
            };
            let count: usize = caps[3].parse().map_err(|_| PackerError::Structure)?;
            let symtab: Vec<String> = caps[4].split('|').map(str::to_string).collect();
            return Ok((payload, symtab, radix, count));
        }
    }
    Err(PackerError::Structure)
}

/// Undo common JS string escapes used in the packer payload.
fn unescape_js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some('\'') => out.push('\''),
                Some('"') => out.push('"'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

struct Unbaser {
    base: u32,
    dict: Option<HashMap<char, u32>>,
}

impl Unbaser {
    fn new(base: u32) -> Result<Self, PackerError> {
        if (2..=36).contains(&base) {
            return Ok(Self { base, dict: None });
        }

        let alphabet_62 = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let alphabet: String = if (37..62).contains(&base) {
            alphabet_62.chars().take(base as usize).collect()
        } else if base == 62 {
            alphabet_62.to_string()
        } else if base == 95 {
            // match npm unpacker alphabet for base 95
            r##"' !"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\]^_`abcdefghijklmnopqrstuvwxyz{|}~'"##
                .to_string()
        } else {
            return Err(PackerError::Radix(base));
        };

        let mut dict = HashMap::new();
        for (i, c) in alphabet.chars().enumerate() {
            dict.insert(c, i as u32);
        }
        Ok(Self {
            base,
            dict: Some(dict),
        })
    }

    fn unbase(&self, value: &str) -> Result<usize, PackerError> {
        if self.dict.is_none() {
            return usize::from_str_radix(value, self.base).map_err(|_| PackerError::Structure);
        }
        let dict = self.dict.as_ref().unwrap();
        let mut ret: u64 = 0;
        for (index, cipher) in value.chars().rev().enumerate() {
            let digit = *dict.get(&cipher).ok_or(PackerError::Structure)? as u64;
            ret += self.base.pow(index as u32) as u64 * digit;
        }
        Ok(ret as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_packed() {
        assert!(detect("eval(function(p,a,c,k,e,d){…}"));
        assert!(!detect("console.log(1)"));
    }
}
