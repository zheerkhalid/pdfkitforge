//! Page ranges as people type them: "1-3, 5, 8-", "all", "odd", "even",
//! "last", "2-last". Pages are 1-based in text and 0-based in the result.

/// Parses `text` for a document of `count` pages. The result keeps the
/// typed order (duplicates removed).
pub fn parse(text: &str, count: usize) -> Result<Vec<usize>, String> {
    let t = text.trim().to_lowercase();
    if count == 0 {
        return Ok(Vec::new());
    }
    if t.is_empty() || t == "all" || t == "*" {
        return Ok((0..count).collect());
    }
    if t == "odd" {
        return Ok((0..count).step_by(2).collect());
    }
    if t == "even" {
        return Ok((1..count).step_by(2).collect());
    }
    let num = |s: &str| -> Result<usize, String> {
        let s = s.trim();
        if s == "last" || s == "end" || s == "z" {
            return Ok(count);
        }
        let n: usize = s
            .parse()
            .map_err(|_| format!("\"{s}\" is not a page number."))?;
        if n == 0 || n > count {
            return Err(format!("There is no page {n} (the document has {count})."));
        }
        Ok(n)
    };
    // "1 - 3" means "1-3": without this it would read as 1, everything, 3.
    let mut t = t.replace('–', "-");
    while t.contains(" -") || t.contains("- ") {
        t = t.replace(" -", "-").replace("- ", "-");
    }
    let mut out = Vec::new();
    let mut seen = vec![false; count];
    for part in t.split([',', ';', ' ']).filter(|p| !p.trim().is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) if a.trim().is_empty() && b.trim().is_empty() => return Err("\"-\" is not a page number.".into()),
            Some((a, b)) => {
                let a = if a.trim().is_empty() { 1 } else { num(a)? };
                let b = if b.trim().is_empty() { count } else { num(b)? };
                (a, b)
            }
            None => {
                let n = num(part)?;
                (n, n)
            }
        };
        let range: Box<dyn Iterator<Item = usize>> = if a <= b {
            Box::new(a..=b)
        } else {
            Box::new((b..=a).rev())
        };
        for p in range {
            if !seen[p - 1] {
                seen[p - 1] = true;
                out.push(p - 1);
            }
        }
    }
    if out.is_empty() {
        return Err("No pages were given.".into());
    }
    Ok(out)
}

/// Writes page indices compactly: [0,1,2,4] -> "1-3, 5".
pub fn format(pages: &[usize]) -> String {
    let mut sorted = pages.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let start = sorted[i];
        let mut end = start;
        while i + 1 < sorted.len() && sorted[i + 1] == end + 1 {
            i += 1;
            end = sorted[i];
        }
        parts.push(if start == end {
            format!("{}", start + 1)
        } else {
            format!("{}-{}", start + 1, end + 1)
        });
        i += 1;
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse("1-3, 5", 10).unwrap(), vec![0, 1, 2, 4]);
        assert_eq!(parse("8-", 10).unwrap(), vec![7, 8, 9]);
        assert_eq!(parse("-2", 10).unwrap(), vec![0, 1]);
        assert_eq!(parse("2-last", 4).unwrap(), vec![1, 2, 3]);
        assert_eq!(parse("3-1", 4).unwrap(), vec![2, 1, 0]);
        assert_eq!(parse("odd", 5).unwrap(), vec![0, 2, 4]);
        assert_eq!(parse("even", 5).unwrap(), vec![1, 3]);
        assert_eq!(parse("", 3).unwrap(), vec![0, 1, 2]);
        assert_eq!(parse("1,1,2", 3).unwrap(), vec![0, 1]);
        assert_eq!(parse("2 - 4", 10).unwrap(), vec![1, 2, 3]);
        assert_eq!(parse("1, 3 –  4; 9", 10).unwrap(), vec![0, 2, 3, 8]);
        assert_eq!(parse("8 -", 10).unwrap(), vec![7, 8, 9]);
        assert!(parse("-", 3).is_err());
        assert!(parse("0", 3).is_err());
        assert!(parse("4", 3).is_err());
        assert!(parse("abc", 3).is_err());
        assert_eq!(format(&[0, 1, 2, 4, 6, 7]), "1-3, 5, 7-8");
    }
}
