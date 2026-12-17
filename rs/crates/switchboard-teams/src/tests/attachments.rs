//! Images people post.

use std::io::Cursor;

use image::{DynamicImage, ImageFormat};
use switchboard_core::content::{ContentBlock, Source};

use super::support::bench::{Options, Said, bench};
use crate::{attachments::IncomingAttachment, tests::assert_matches};

pub fn png(width: u32, height: u32) -> Vec<u8> {
    let mut data = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(width, height)
        .write_to(&mut data, ImageFormat::Png)
        .expect("written");
    data.into_inner()
}

fn attachment(
    name: &str,
    media_type: &str,
    content: Result<Vec<u8>, &'static str>,
) -> IncomingAttachment {
    IncomingAttachment {
        name: name.to_owned(),
        media_type: media_type.to_owned(),
        content,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn images_reach_the_agent_and_other_files_are_named() {
    let bench = bench(Options::default()).await;
    let root = bench
        .say_to(
            0,
            Said {
                attachments: vec![
                    attachment("screenshot.png", "image/png", Ok(png(4, 4))),
                    attachment("broken.png", "image/png", Ok(b"no image".to_vec())),
                    attachment("report.xlsx", "file", Err("type not supported")),
                ],
                ..Said::new("What is wrong here?")
            },
        )
        .await;
    let content = bench.sessions.inspect(&bench.owner(&root).await, |stored| {
        stored.created_with.first_message.clone()
    });
    let images: Vec<&ContentBlock> = content
        .iter()
        .filter(|block| matches!(block, ContentBlock::Image { .. }))
        .collect();
    let [
        ContentBlock::Image {
            source: Source::File { file_id },
        },
    ] = images.as_slice()
    else {
        panic!("one stored image, not {images:?}");
    };
    let files = bench.sessions.files();
    assert_eq!(files.get(file_id).expect("stored").1, png(4, 4));
    assert_matches(
        &bench.latest_first_text(),
        r"\[attachment not supported\] name=report\.xlsx type=file",
    );
    let notes = bench
        .world
        .own_posts(|post| post.text.starts_with("ℹ️ Not passed to the agent: "));
    assert_eq!(notes.len(), 1);
    assert!(notes[0].text.contains("report.xlsx (type not supported)"));
    assert!(notes[0].text.contains("broken.png ("));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_larger_than_allowed_is_refused() {
    let bench = bench(Options {
        env: &[("ATTACHMENT_MAX_MB", "1")],
        ..Options::default()
    })
    .await;
    let large = vec![0; 1024 * 1024 + 1];
    let root = bench
        .say_to(
            0,
            Said {
                attachments: vec![attachment("large.png", "image/png", Ok(large))],
                ..Said::new("Look")
            },
        )
        .await;
    bench
        .shows(&root, "ℹ️ Not passed to the agent: large.png (too large).")
        .await;
    assert!(bench.sessions.files().is_empty());
    bench.stop().await;
}
