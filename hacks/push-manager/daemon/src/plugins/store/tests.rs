//! Tests with the names and values of the ones in Go. The helpers of a job are not here: a set or a
//! bundle comes ready.

mod apply;
mod cuts;
mod files;
mod links;
mod packs;
mod place;
mod recorded;
mod rows;
mod shares;
pub mod shop;
mod turns;

use super::super::disk::cut::{self, How};
use super::super::disk::{self, Clock};
use super::super::job::{Job, take_back};
use super::super::packs::{clean_name, free_name};
use super::super::recipe::{Package, Presets, Recipe};
use super::super::rows::{Missing, Row, RowPack};
use super::super::state::{
    Pack, Pending, Plugin, READY, REMOVING, RESTART, STAGED as WAITS, State,
};
use super::*;
use crate::files::steps;
use crate::run::Stop;
use crate::tests::go::Folder as Temp;
use sha2::{Digest, Sha256};
use shop::*;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::time::SystemTime;

fn hash_of(data: &str) -> String {
    let sum = Sha256::digest(data);
    sum.iter().map(|b| format!("{b:02x}")).collect()
}
