//! Strict, deduplicated, order-preserving page range parser ("1-3, 7, 10-12").

use std::collections::HashSet;

pub fn parse_page_range(spec: &str, total_pages: usize) -> Result<Vec<usize>, String> {
    if total_pages == 0 {
        return Err("Tài liệu PDF không có trang nào.".to_string());
    }

    let trimmed = spec.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("all")
        || trimmed.eq_ignore_ascii_case("tất cả")
        || trimmed.eq_ignore_ascii_case("tat ca")
        || trimmed == "*"
    {
        return Ok((0..total_pages).collect());
    }

    let mut result: Vec<usize> = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();

    for raw_part in trimmed.split(|c| c == ',' || c == ';') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }

        if let Some((start_s, end_s)) = part.split_once('-') {
            let start: usize = start_s
                .trim()
                .parse()
                .map_err(|_| format!("Trang bắt đầu không hợp lệ trong '{}'.", part))?;
            let end: usize = end_s
                .trim()
                .parse()
                .map_err(|_| format!("Trang kết thúc không hợp lệ trong '{}'.", part))?;

            if start == 0 || end == 0 {
                return Err(format!("Số trang phải bắt đầu từ 1 (lỗi tại '{}').", part));
            }
            if start > end {
                return Err(format!(
                    "Khoảng trang không hợp lệ '{}': trang đầu lớn hơn trang cuối.",
                    part
                ));
            }
            if end > total_pages {
                return Err(format!(
                    "Trang {} vượt quá tổng số trang của PDF ({} trang).",
                    end, total_pages
                ));
            }

            for p in start..=end {
                let idx = p - 1;
                if seen.insert(idx) {
                    result.push(idx);
                }
            }
        } else {
            let page: usize = part
                .parse()
                .map_err(|_| format!("Số trang không hợp lệ: '{}'.", part))?;
            if page == 0 {
                return Err("Số trang phải bắt đầu từ 1.".to_string());
            }
            if page > total_pages {
                return Err(format!(
                    "Trang {} vượt quá tổng số trang của PDF ({} trang).",
                    page, total_pages
                ));
            }
            let idx = page - 1;
            if seen.insert(idx) {
                result.push(idx);
            }
        }
    }

    if result.is_empty() {
        return Err("Chưa chọn trang nào hợp lệ.".to_string());
    }

    Ok(result)
}

pub fn format_page_indices(indices: &[usize]) -> String {
    if indices.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut start = indices[0] + 1;
    let mut prev = start;

    for &idx in &indices[1..] {
        let curr = idx + 1;
        if curr == prev + 1 {
            prev = curr;
        } else {
            if start == prev {
                parts.push(start.to_string());
            } else {
                parts.push(format!("{}-{}", start, prev));
            }
            start = curr;
            prev = curr;
        }
    }
    if start == prev {
        parts.push(start.to_string());
    } else {
        parts.push(format!("{}-{}", start, prev));
    }

    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_ranges() {
        let pages = parse_page_range("1-3, 7, 10-12", 15).unwrap();
        assert_eq!(pages, vec![0, 1, 2, 6, 9, 10, 11]);
        assert_eq!(format_page_indices(&pages), "1-3, 7, 10-12");
    }

    #[test]
    fn test_invalid_ranges() {
        assert!(parse_page_range("0-2", 5).is_err());
        assert!(parse_page_range("5-3", 10).is_err());
        assert!(parse_page_range("1-20", 10).is_err());
        assert!(parse_page_range("abc", 10).is_err());
    }
}
