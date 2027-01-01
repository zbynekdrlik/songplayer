//! The migrations in order, as `(version, SQL)` tuples: `run_migrations`
//! applies each one not applied yet. Split out of `db/mod.rs` at its
//! 1000-line cap (#410): V1-V45 are `mod.rs`'s own consts, each later one
//! its own `migration_vN` module, declared here.

/// All migrations as (version, SQL) tuples.
/// Each SQL string may contain multiple statements separated by semicolons.
pub(super) const MIGRATIONS: &[(i32, &str)] = &[
    (1, super::MIGRATION_V1),
    (2, super::MIGRATION_V2),
    (3, super::MIGRATION_V3),
    (4, super::MIGRATION_V4),
    (5, super::MIGRATION_V5),
    (6, super::MIGRATION_V6),
    (7, super::MIGRATION_V7),
    (8, super::MIGRATION_V8),
    (9, super::MIGRATION_V9),
    (10, super::MIGRATION_V10),
    (11, super::MIGRATION_V11),
    (12, super::MIGRATION_V12),
    (13, super::MIGRATION_V13),
    (14, super::MIGRATION_V14),
    (15, super::MIGRATION_V15),
    (16, super::MIGRATION_V16),
    (17, super::MIGRATION_V17),
    (18, super::MIGRATION_V18),
    (19, super::MIGRATION_V19),
    (20, super::MIGRATION_V20),
    (21, super::MIGRATION_V21),
    (22, super::MIGRATION_V22),
    (23, super::MIGRATION_V23),
    (24, super::MIGRATION_V24),
    (25, super::MIGRATION_V25),
    (26, super::MIGRATION_V26),
    (27, super::MIGRATION_V27),
    (28, super::MIGRATION_V28),
    (29, super::MIGRATION_V29),
    (30, super::MIGRATION_V30),
    (31, super::MIGRATION_V31),
    (32, super::MIGRATION_V32),
    (33, super::MIGRATION_V33),
    (34, super::MIGRATION_V34),
    (35, super::MIGRATION_V35),
    (36, super::MIGRATION_V36),
    (37, super::MIGRATION_V37),
    (38, super::MIGRATION_V38),
    (39, super::MIGRATION_V39),
    (40, super::MIGRATION_V40),
    (41, super::MIGRATION_V41),
    (42, super::MIGRATION_V42),
    (43, super::MIGRATION_V43),
    (44, super::MIGRATION_V44),
    (45, super::MIGRATION_V45),
    (46, migration_v46::MIGRATION_V46),
    (47, migration_v47::MIGRATION_V47),
    (48, migration_v48::MIGRATION_V48),
    (49, migration_v49::MIGRATION_V49),
    (50, migration_v50::MIGRATION_V50),
    (51, migration_v51::MIGRATION_V51),
    (52, migration_v52::MIGRATION_V52),
    (53, migration_v53::MIGRATION_V53),
    (54, migration_v54::MIGRATION_V54),
    (55, migration_v55::MIGRATION_V55),
    (56, migration_v56::MIGRATION_V56),
    (57, migration_v57::MIGRATION_V57),
    (58, migration_v58::MIGRATION_V58),
    (59, migration_v59::MIGRATION_V59),
    (60, migration_v60::MIGRATION_V60),
    (61, migration_v61::MIGRATION_V61),
];

#[path = "migration_v46.rs"]
mod migration_v46;
#[path = "migration_v47.rs"]
mod migration_v47;
#[path = "migration_v48.rs"]
mod migration_v48;
#[path = "migration_v49.rs"]
mod migration_v49;
#[path = "migration_v50.rs"]
mod migration_v50;
#[path = "migration_v51.rs"]
mod migration_v51;
#[path = "migration_v52.rs"]
mod migration_v52;
#[path = "migration_v53.rs"]
mod migration_v53;
#[path = "migration_v54.rs"]
mod migration_v54;
#[path = "migration_v55.rs"]
mod migration_v55;
#[path = "migration_v56.rs"]
mod migration_v56;
#[path = "migration_v57.rs"]
mod migration_v57;
#[path = "migration_v58.rs"]
mod migration_v58;
#[path = "migration_v59.rs"]
mod migration_v59;
#[path = "migration_v60.rs"]
mod migration_v60;
#[path = "migration_v61.rs"]
mod migration_v61;
