use opencode_service::delegate;
use opencode_util::error;

use super::Context;
use crate::args::ServeArgs;

pub fn run(_context: &Context, _args: &ServeArgs) -> error::Result<()> {
    Err(delegate::forward().into())
}
