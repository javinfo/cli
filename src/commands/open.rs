use color_eyre::eyre::Result;

use crate::cli::OpenArgs;
use crate::commands::serve;

/// Top-level `javinfo open` — alias for `serve open`.
pub async fn run(args: OpenArgs) -> Result<()> {
    serve::run_open(args).await
}
