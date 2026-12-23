# Storage and memory

This page defines how cache data is written to disk, how it is protected, and how Rivqen reacts to memory pressure.

**Status:** <Badge type="tip" text="FACT" /> for sections 1 to 3 (the reference driver of WP-07 S2) and for the items marked in section 4; <Badge type="info" text="DESIGN" /> for the platform directories, the key wrap and the memory signals. [ADR-004](/engineering/architecture/adr/ADR-004-cache-storage) (format) and [ADR-011](/engineering/architecture/adr/ADR-011-cache-encryption) (encryption) are Accepted (H-152, H-153, [WP-07 S2](/engineering/plan/sprints/WP-07-S2)).

[[toc]]

## 1. Disk layout

<Badge type="tip" text="FACT" /> The reference driver `rivqen_store::driver::FileStore` (crate `rivqen-store`, WP-07 S2) uses the layout of [ADR-004](/engineering/architecture/adr/ADR-004-cache-storage) §1:

```text
<root>/                      # given by the adapter; only the store uses it
└── schema-1/                # cache schema version
    ├── meta.sqlite          # metadata, WAL mode (+ -wal, -shm)
    ├── files/<hh>/<file-id>.rqf   # one sealed file per entry version
    └── tmp/<file-id>.tmp    # files that are not promoted yet
```

A file id is 16 random bytes. A file name has no partition, no key and no host. On Unix the directories have mode 0700 and the files mode 0600.

### Symbolic links

<Badge type="tip" text="FACT" /> The rules for symbolic links (H-188, WP-09 S3 FX-12):

- A link in a component above `<root>` is accepted. At open, the driver resolves the parent of `<root>` once with `fs::canonicalize`, joins the last component of `<root>` to it without resolving it (security review M-1), and uses that path for every later file operation: the database, the reset, the entry files, `tmp/` and recovery. On macOS the temporary directories and on iOS the app containers are under `/var`, which is a link to `/private/var`.
- `<root>` itself must not be a link, also when it is given as `<root>/.` or `<root>/`. The driver reads it with `lstat` before and after it resolves the parent and gives `Unavailable` (`driver.open`) for a link. A `<root>` whose last component is not a normal name (`..`, `/`, an empty path) is `Unavailable` too. A missing `<root>` is created when its parent exists.
- A link inside the store is refused, as before: `schema-1/`, `files/` and `tmp/` (`Unavailable` at open), `meta.sqlite` and its `-wal` and `-shm` files (`SQLITE_OPEN_NOFOLLOW`, `create_new`), the reset marker, and entry files (a read gives `Corrupted`; recovery removes the link and never follows it).
- `MetaDb::open(dir)` and `MetaDb::open_or_reset(dir, random)` apply the same rule to `dir`: a link above `dir` is accepted, `dir` itself must not be a link (`Unavailable`, `meta.open`).
- These refusals hold when no other writer changes the store directory at the same time. The checks inside the store are path-based: the reset marker, the directory syncs, the removals of a reset, recovery and the commit use paths, so a directory link that another writer puts in after the check is followed. A handle-based design (`openat`, `unlinkat`) is an open follow-up (R-19).

The driver resolves the root once. If another process replaces a component above the root with a link after the open, the store keeps the path that it resolved at open.

<Badge type="info" text="DESIGN" /> The base directory on each platform (WP-10, WP-11):

| Platform | Base directory | Backup |
|---|---|---|
| Android | `context.noBackupFilesDir` | Excluded from auto backup |
| iOS | `Library/Application Support/` with `isExcludedFromBackup` | Excluded from iCloud backup |

## 2. Atomic write procedure

<Badge type="tip" text="FACT" /> The driver commits in the five steps of `rivqen_cache::txn::CommitStep` (ADR-004 §2):

1. `WriteTemp`: write the sealed content to `tmp/`.
2. `SyncTemp`: sync the file.
3. `Promote`: rename it to `files/<hh>/` and sync both directories.
4. `CommitMeta`: check the preconditions and write the row in one SQLite transaction. This is the commit point.
5. `RemoveOld`: unlink the files that no row names.

At start, `recover` removes the directories of other schema versions, every file in `tmp/`, every file that no row names, every row whose file is missing or has a wrong length, and the expired disabled-key records.

<Badge type="tip" text="FACT" /> Fault tests: the driver contract suite stops the driver after each step, and `crates/rivqen-store/tests/driver_kill.rs` ends a child process with `SIGKILL` after each step of each transaction kind. The entry is the old or the new version, never a mix ([testing](/engineering/quality/testing)). Limit: a host test cannot cut the power; the syncs are checked by review.

## 3. Encryption

<Badge type="tip" text="FACT" /> Implemented in `rivqen_store::crypto` as [ADR-011](/engineering/architecture/adr/ADR-011-cache-encryption) defines. The key wrap on the platforms is design (WP-10, WP-11).

| Item | Design |
|---|---|
| Scope | Every entry: scoped entries with the key of their partition, `public` entries with the key of `public` (H-151) |
| Algorithm | AEAD: XChaCha20-Poly1305 from the crate `chacha20poly1305` (H-147) |
| Keys | One data key per partition, from the key port (`KeyProvider`). On a device the data key is wrapped by a platform key (Android Keystore / iOS Keychain with `ThisDeviceOnly`) |
| Nonce | Random 192-bit per seal, from the key port |
| Associated data | Role (`file` or `row`), schema version, partition, cache key and file id, each with its length: a file or a row that is moved does not open |
| Sealed metadata | The host, the store time, the protocol, the `Vary` entries, the validators, the freshness inputs and the page fields of a row |
| Logout | Delete the partition key first (crypto-shredding), then remove the rows, then the files. When the key store is locked, the rows still go and the epoch grows; the caller runs the revoke again |

::: warning No "secure delete" promise
Flash storage uses wear leveling. Overwriting a file does not guarantee that old bytes are gone. Rivqen relies on **key deletion**, not on overwriting.
:::

## 4. Memory management

| Event | Android | iOS | Core action |
|---|---|---|---|
| Moderate pressure | `onTrimMemory(TRIM_MEMORY_RUNNING_LOW)` / `BACKGROUND` | Memory warning | Halve L1; stop prefetch |
| Critical pressure | `TRIM_MEMORY_RUNNING_CRITICAL` / `COMPLETE` | Memory warning while backgrounded | Clear L1; cancel background sessions |
| Process kill | Process death | Jetsam | Nothing to do; L2 is consistent by design |

<Badge type="tip" text="FACT" /> `rivqen_cache::memory::L1Cache` keeps its values within a byte budget: `get` marks a value as the most recently used, and `insert` evicts the least recently used values until the new one fits. A value larger than the budget gives `OverBudget`; an older value of the same key is removed, and no other value changes. On `Moderate` pressure it evicts the least recently used values until at most half of the budget (rounded down) is in use; on `Critical` it clears. Its methods are `used_bytes` (the bytes in use, never over the budget), `budget_bytes`, `remove_partition` (removes every value of a partition, R-CACHE-04) and `on_pressure(level)` (the rule above). `rivqen_cache::quota::plan_eviction` names the L2 entries to remove for a new entry: the least recently used entries of the partition of the writer first, then of the other partitions, in the order of last use and then of the key. `rivqen_cache::inflight::InFlight` (methods: [stampede control](/engineering/cache/policy#_5-stampede-control)) gives one leader for each request partition and key (R-CACHE-07); it never uses `public` as a key, so two profiles never share one network request (DL-202). The signals of the platforms and the wiring to sessions are WP-08, WP-10 and WP-11.

## 5. Library candidates

| Need | Candidate | Note |
|---|---|---|
| Ref-counted byte chunks | `bytes` | Copies may still happen at the FFI boundary |
| Small vectors | `smallvec` | Only if profiles show benefit |
| Scoped arenas | `bumpalo` | Never keep arena references beyond one operation |
| Concurrent memory cache | `moka` | Compare with a simple sharded LRU and binary size |
| Metadata | `rusqlite` with bundled SQLite | Atomic transactions, WAL |
| Memory-mapped reads | `memmap2` | Risky with concurrent invalidation; needs a platform audit |
| Allocator | System allocator | Do not replace the global allocator inside an SDK |

Measure `allocated_bytes`, `peak_live_bytes`, `ffi_copy_bytes`, `retained_cache_bytes`, allocations per page, RSS/PSS and cleanup time. The goal is less memory **without** loss of correctness, not the largest number of libraries.

## 6. Driver contract

<Badge type="tip" text="FACT" /> The core talks to a store only through the trait `rivqen_cache::driver::StorageDriver` (`crates/rivqen-cache/src/driver.rs`). No core crate depends on `rivqen-store` (ADR-001, DL-180).

| Method | What it does | Errors |
|---|---|---|
| `recover(now)` | Runs at start, before any other call. Brings the store to one committed version for each entry and removes the disabled-key records whose time is before `now`. Gives a `RecoveryReport` (`orphans_removed`, `entries_removed`) | `Unavailable` |
| `read(partition, key, now)` | The entry of `key`, checked against its stored hashes. A key that is disabled at `now` has no entry | `Corrupted` (the driver removed the entry), `Unavailable` |
| `apply(transaction)` | Applies one `CacheTransaction` atomically, or refuses it. Gives a `TxnOutcome` | `Unavailable` (the store holds the state before the call) |
| `partition_epoch(partition)` | The current epoch of a partition | `Unavailable` |
| `site_epoch()` | The current epoch of the site clear | `Unavailable` |
| `key_disabled(partition, key, now)` | True when the key is disabled at `now` (CL-19) | `Unavailable` |
| `list()` | Every entry as an `EntrySummary`, without content | `Unavailable` |
| `touch(partition, key, now)` | Records the use of an entry (the eviction order). A driver may keep it in memory and write it later | `Unavailable` |

| Name in the code | Kind | What it does |
|---|---|---|
| `StoreError` | Struct | A `StoreErrorKind` and the static name of the driver operation (`op`). It holds no path, key, URL or content |
| `StoreErrorKind::Unavailable` | Enum variant | The driver cannot read or write: disk full, I/O error, key of the partition not available. Error code `STORAGE_UNAVAILABLE` (H-148) |
| `StoreErrorKind::Corrupted` | Enum variant | An entry failed its integrity or schema check and the driver removed it. Error code `CACHE_CORRUPTED` (R-CACHE-06) |
| `EntrySummary` | Struct | One row of `list`: `meta` (`EntryMeta`), `version` and `size_bytes` |
| `txn::TxnOp` | Enum (`non_exhaustive`) | One change: `Replace`, `UpdateFields`, `Remove`, `DisableKey`, `RevokePartition`, `ClearSite` |
| `txn::TxnOutcome` | Enum | `Applied { version }` (the new version for `Replace` and `UpdateFields`), or `Refused(Refused)`. A refusal writes nothing |
| `txn::EntryVersion` | Struct | The version of an entry: a `u64` |

The preconditions of a transaction (`Expect`, `Writer`, the two epochs) and the order of their checks are in the module documentation of `crates/rivqen-cache/src/txn.rs`.

## 7. Code names of `rivqen-store`

<Badge type="tip" text="FACT" /> `rivqen-store` is adapter code. The design of the encryption is in [ADR-011](/engineering/architecture/adr/ADR-011-cache-encryption) and of the format in [ADR-004](/engineering/architecture/adr/ADR-004-cache-storage). This section lists names only.

### Metadata: `rivqen_store::meta`

| Name in the code | Kind | What it does |
|---|---|---|
| `MetaDb::open(dir)` | Function | Opens `dir/meta.sqlite` or creates it with every counter at 0. Gives `Corrupted` for a damaged database |
| `MetaDb::open_or_reset(dir, random)` | Function | As `open`. On `Corrupted` it empties the schema directory and starts a store whose counters start at random 62-bit values. Gives `(MetaDb, Opened)` |
| `MetaDb::transaction(f)` | Function | Runs `f` in one `BEGIN IMMEDIATE` transaction. It commits when `f` gives `Ok` and rolls back when `f` gives `Err` or panics |
| `MetaDb::settings()` | Function | The effective `Settings` of the connection |
| `Settings` | Struct | `journal_mode_wal`, `synchronous_full`, `foreign_keys`, `busy_timeout_ms`, `fullfsync`, `checkpoint_fullfsync`. `Settings::REQUIRED` is what `open` requires |
| `Opened` | Enum | `Kept` (data kept) or `Reset` (the database was `Corrupted` and was reset) |
| `MetaTxn` | Struct | The handle that `transaction` passes to `f`. Row operations: `row`, `put_row`, `delete_row`, `delete_rows_of_partition`, `rows`, `rows_of_partition`, `remove_undecodable_rows`, `touch`. Epoch and counter operations: `partition_epoch`, `bump_partition_epoch`, `site_epoch`, `bump_site_epoch`, `next_version`. Disabled-key operations: `disable`, `disabled_until`, `delete_disabled_of_partition`, `delete_all_disabled`, `purge_disabled` |
| `Row` | Struct | One stored row: `partition`, `key`, `host`, `version`, `file_id`, `content_bytes`, `stored_at`, `last_used_at`, `sealed` |

### Seal, file and row: `rivqen_store::crypto`

| Name in the code | Kind | What it does |
|---|---|---|
| `Aad` | Struct | The associated data of a seal: `Aad::new(role, schema_version, partition, key, file_id)` |
| `FileId` | Struct | A file id: 16 random bytes (`new`, `from_bytes`, `to_hex`, `from_hex`) |
| `FileContent`, `RowContent` | Struct | The decoded content of an entry file (`page`, `template`, `data`) and of a sealed row (host, store time, protocol, `Vary` entries, validators, freshness inputs, page fields) |
| `DecodeLimits` | Struct | The size limits of the decoders. `from_resource_limits(&ResourceLimits)` builds them from a core configuration. A value over a limit is `Corrupted` |
| `encode_file`, `decode_file` | Function | A `SnapshotBody` to the plain file content, and back (with `DecodeLimits`) |
| `encode_row`, `decode_row` | Function | An `EntryMeta` with its page fields to the plain row content, and back (with `DecodeLimits`) |

Source: `crates/rivqen-store/src/meta.rs`, `meta/txn.rs`, `crypto.rs` and `crypto/`.

### File and row format

<Badge type="tip" text="FACT" /> Constants of `rivqen-store`. The format is in ADR-004 and ADR-011.

| Constant | Value | Meaning | Source |
|---|---|---|---|
| `MAGIC` | `RQS1` (4 bytes) | Start of a sealed value | `crypto/seal.rs` |
| `NONCE_BYTES` | 24 | XChaCha20 nonce | `crypto/seal.rs` |
| `TAG_BYTES` | 16 | Poly1305 tag | `crypto/seal.rs` |
| `SEAL_OVERHEAD` | 44 | `MAGIC` + nonce + tag | `crypto/seal.rs` |
| `SEAL_DOMAIN` | `rivqen-seal-v1` | Domain tag at the start of the associated data | `crypto/seal.rs` |
| `KEY_BYTES` | 32 | Length of a data key | `crypto.rs` |
| `FILE_FORMAT` | 1 | Format byte inside a file | `crypto/file.rs` |
| `ROW_FORMAT` | 2 | Format byte inside a sealed row | `crypto/row.rs` |
| `META_FORMAT` | 1 | Format of the metadata database | `meta.rs` |
| `MAX_SEALED_BYTES` | 1 048 576 (1 MiB) | Longest sealed row | `meta.rs` |
| `MAX_HOST_BYTES` | 253 | Longest host in a row | `meta.rs` |
| `DB_FILE` | `meta.sqlite` | Name of the database | `meta.rs` |
| `RESET_MARKER` | `meta.reset` | Name of the reset marker | `meta.rs` |
| `FILES_DIR` | `files` | Directory of entry files | `driver/layout.rs` |
| `TMP_DIR` | `tmp` | Directory of files not promoted yet | `driver/layout.rs` |
| `FILE_EXT` | `rqf` | Extension of an entry file | `driver/layout.rs` |
| `TEMP_EXT` | `tmp` | Extension of a temporary file | `driver/layout.rs` |
| `SCHEMA_PREFIX` | `schema-` | Prefix of a schema directory | `driver/layout.rs` |

### Feature `test-support`

<Badge type="tip" text="FACT" /> The feature `test-support` of `rivqen-store` turns on the fault points of `FileStore` (`stop_after`, `fail_at`, `restart`) and the test key provider `HostKeys`. Only the tests of the crate turn it on (H-154; DL-212 item f, DL-214 item e). A release build must **not** turn it on. The step `store-no-test-api` of `tools/fulltest.sh` builds the library without the feature, with `clippy -D warnings` and `cargo doc`, to check that the library works without it.

## Related

- [Dependencies](/engineering/core/dependencies)
- [Cryptography](/engineering/security/crypto)
