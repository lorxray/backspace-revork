//! The Rust port of `src/stickers.ts`.

#![forbid(unsafe_code)]

/// Port of `stickerUrl` (`src/stickers.ts:24`).
pub fn sticker_url(value: String) -> Result<Option<String>, String> {
    let Some(candidate) = value.strip_prefix("sticker:") else {
        return Ok(None);
    };
    let Ok(url) = url::Url::parse(candidate) else {
        return Ok(None);
    };
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some_and(|value| !value.is_empty())
        || url.fragment().is_some_and(|value| !value.is_empty())
        || url.as_str() != candidate
    {
        return Ok(None);
    }
    let id = url
        .path()
        .strip_prefix("/api/stickers/assets/")
        .and_then(|path| path.strip_suffix(".webp"));
    Ok(id
        .filter(|id| {
            id.len() == 64
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
        .map(|_| candidate.to_owned()))
}

/// Port of `stickerIdOf` (`src/stickers.ts:38`).
pub fn sticker_id_of(value: String) -> Result<Option<String>, String> {
    Ok(sticker_url(value)?.and_then(|url| {
        url.rsplit('/')
            .next()?
            .strip_suffix(".webp")
            .map(str::to_owned)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_canonical_http_asset_tokens() {
        let id = "ab".repeat(32);
        let address = format!("https://example.test/api/stickers/assets/{id}.webp");
        assert_eq!(
            sticker_url(format!("sticker:{address}")),
            Ok(Some(address.clone()))
        );
        assert_eq!(sticker_id_of(format!("sticker:{address}")), Ok(Some(id)));
        assert_eq!(sticker_url(format!("sticker:{address}?x=1")), Ok(None));
        assert_eq!(
            sticker_url(format!(
                "sticker:{}",
                address.replace("example.test", "Example.test")
            )),
            Ok(None)
        );
    }
}
