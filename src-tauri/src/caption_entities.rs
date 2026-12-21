//! Optional, offline proper-name hints for a single subtitle.
const MAX_CHARS: usize = 600;
const MAX_ENTITIES: usize = 6;

extern "C" {
    fn ls_caption_entities(
        input: *const u8,
        length: usize,
        ranges: *mut usize,
        capacity: usize,
    ) -> usize;
}

fn eligible(text: &str) -> bool {
    text.len() <= MAX_CHARS * 4
        && (2..=MAX_CHARS).contains(&text.chars().count())
        && !text.trim().is_empty()
}

fn extract(text: &str) -> Vec<String> {
    let mut ranges = [0usize; 2 * MAX_ENTITIES];
    // SAFETY: Swift borrows both buffers only for this call. Capacity and return
    // value count individual offsets, two per name. Slice the original UTF-8.
    let count = unsafe {
        ls_caption_entities(text.as_ptr(), text.len(), ranges.as_mut_ptr(), ranges.len())
    };
    ranges[..count.min(ranges.len())]
        .chunks_exact(2)
        .filter_map(|pair| text.get(pair[0]..pair[1]))
        .map(str::to_owned)
        .collect()
}

#[tauri::command]
pub async fn caption_entities(text: String) -> Vec<String> {
    if !eligible(&text) {
        return Vec::new();
    }
    tauri::async_runtime::spawn_blocking(move || extract(&text))
        .await
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::async_runtime::block_on;

    const EN: &str = "📅 Barack Obama visited Microsoft in Seattle and New York.";
    const ZH: &str = "张伟在上海与王芳会面，随后去北京大学。";

    #[test]
    fn unicode_input_limit_counts_scalars_instead_of_bytes() {
        assert!(eligible(&"字".repeat(600)));
        assert!(eligible(&"🗓".repeat(600)));
        assert!(!eligible(&"字".repeat(601)));
        for text in ["", "a", "    ", "\n\t"] {
            assert!(!eligible(text));
        }
        assert!(block_on(caption_entities(EN.repeat(13))).is_empty());
    }

    #[test]
    fn names_are_unique_bounded_original_substrings_even_after_emoji() {
        let many =
            format!("{EN} {EN} Alice Smith traveled from London to Boston, Paris, Tokyo and Rome.");
        for text in [EN, ZH, &many, "René and Jose\u{301} met in Paris."] {
            let names = block_on(caption_entities(text.to_owned()));
            assert!(names.len() <= MAX_ENTITIES);
            for (i, name) in names.iter().enumerate() {
                assert!(text.contains(name));
                assert!((2..=20).contains(&name.chars().count()));
                assert!(!names[..i].contains(name));
            }
        }
    }

    // Run separately for a fresh process. Named entity assets differ across Macs.
    #[test]
    #[ignore = "measures local NaturalLanguage with installed English name tags"]
    fn measure_synthetic_captions() {
        use std::time::Instant;
        for text in [EN, ZH] {
            let start = Instant::now();
            let names = block_on(caption_entities(text.to_owned()));
            let first = start.elapsed();
            let mut warm = Vec::new();
            for _ in 0..50 {
                let start = Instant::now();
                let result = block_on(caption_entities(text.to_owned()));
                warm.push(start.elapsed());
                assert_eq!(result, names);
            }
            warm.sort_unstable();
            eprintln!(
                "{text} {names:?} first={first:?} warm median={:?} p95={:?}",
                warm[25], warm[47]
            );
            if text == EN {
                assert!(names
                    .iter()
                    .any(|name| name == "Microsoft" || name == "Seattle"));
            }
        }
    }
}
