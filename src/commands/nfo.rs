use std::io::Write;

use color_eyre::eyre::{bail, Result};

use crate::cli::{NfoArgs, NfoWriteArg};
use crate::nfo::layout::WriteMode;
use crate::nfo::provider::effective_providers;
use crate::nfo::run::{self, NfoOptions};

pub async fn run(args: NfoArgs) -> Result<()> {
    let write = match args.write {
        None => WriteMode::Off,
        Some(NfoWriteArg::Default) => WriteMode::Default,
        Some(NfoWriteArg::Torrent) => WriteMode::Torrent,
    };
    let plan = effective_providers(write.torrents(), &args.provider);

    let json = args.json;
    let on_item = if json {
        None
    } else {
        eprintln!("scanning {} …", args.path.display());
        Some(Box::new(|it: &run::NfoItem| {
            println!("{}", run::render_item_line(it));
            let _ = std::io::stdout().flush();
        }) as run::ItemSink)
    };

    let summary = run::run(
        &args.path,
        &NfoOptions {
            write,
            providers: plan.providers.clone(),
            dry_run: args.dry_run,
            force: args.force,
            no_images: args.no_images,
            no_trailer: args.no_trailer,
            max_gallery: args.max_gallery,
        },
        on_item,
    )
    .await?;

    if json {
        if let Some(w) = &plan.warning {
            eprintln!("{w}");
        }
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        run::print_human(&summary, &plan);
    }

    let hard = summary.fatal.is_some() || summary.errors > 0;
    if hard && summary.written == 0 && summary.skipped == 0 {
        if let Some(f) = summary.fatal {
            bail!("{f}");
        }
        bail!("nothing written");
    }
    Ok(())
}
