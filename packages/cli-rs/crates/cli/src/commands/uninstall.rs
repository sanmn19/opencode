use opencode_service::delegate;
use opencode_util::error;

use super::Context;
use crate::args::UninstallArgs;

pub fn run(_context: &Context, _args: &UninstallArgs) -> error::Result<()> {
    Err(delegate::forward().into())
}
