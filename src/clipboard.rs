use anyhow::{Context, Result, anyhow};
use std::io::Read;
use wl_clipboard_rs::copy;
use wl_clipboard_rs::paste::{self, ClipboardType, MimeType as PasteMimeType, Seat};

pub fn read() -> Result<String> {
    let (mut reader, _) = paste::get_contents(
        ClipboardType::Regular,
        Seat::Unspecified,
        PasteMimeType::Text,
    )
    .map_err(describe_paste_failure)?;
    let mut contents = Vec::new();
    reader
        .read_to_end(&mut contents)
        .context("could not read the clipboard contents")?;
    String::from_utf8(contents).map_err(|_| anyhow!("the clipboard text is not valid UTF-8"))
}

fn describe_paste_failure(error: paste::Error) -> anyhow::Error {
    match error {
        paste::Error::ClipboardEmpty => anyhow!("the clipboard is empty"),
        paste::Error::NoMimeType => anyhow!("the clipboard holds no text"),
        other => anyhow!("could not read the clipboard: {other}"),
    }
}

pub fn write(text: &str) -> Result<()> {
    copy::Options::new()
        .copy(
            copy::Source::Bytes(text.as_bytes().into()),
            copy::MimeType::Text,
        )
        .map_err(|error| anyhow!("could not write the clipboard: {error}"))
}
