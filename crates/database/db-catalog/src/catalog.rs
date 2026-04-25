use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use db_common::{DbError, Result};

use crate::codec::{decode_catalog, encode_catalog};

include!("catalog/types.rs");
include!("catalog/defaults.rs");
include!("catalog/constructors.rs");
include!("catalog/tables.rs");
include!("catalog/indexes_stats.rs");
include!("catalog/persistence.rs");
