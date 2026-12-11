//! Multi-purpose `nixdex` tool — currently provides package search by attribute
//! and description from the `packages.json` sidecar.

use nixdex_cli::default_db_dir;
use std::io::IsTerminal;
use std::io::Write;
use std::path::PathBuf;

use clap::{CommandFactory, Parser};
use clap_complete::{Shell, generate, generate_to};
use color_eyre::eyre::WrapErr;

use nixdex_cli::{index, locate, tui};
use nixdex_core::package_search::{SearchDb, SearchField, SearchSort};
use nixdex_history::HistoryDb;
use nixdex_options::OptionsDb;

/// Detect which comma command is available on `$PATH` ("," or "comma").
/// Returns the detected command token, or `None` if neither is available.
#[cfg(unix)]
fn comma_available() -> Option<&'static str> {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path).find_map(|dir| {
            // Prefer "," over "comma" when both are available
            let comma_candidate = dir.join(",");
            if comma_candidate.is_file()
                && std::fs::metadata(&comma_candidate)
                    .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
            {
                return Some(",");
            }
            let comma_name_candidate = dir.join("comma");
            if comma_name_candidate.is_file()
                && std::fs::metadata(&comma_name_candidate)
                    .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
            {
                return Some("comma");
            }
            None
        })
    })
}

#[cfg(not(unix))]
fn comma_available() -> Option<&'static str> {
    None
}

/// Color policy for terminal output.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum Color {
    Always,
    Never,
    Auto,
}

impl Color {
    fn use_color(self) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => std::io::stdout().is_terminal(),
        }
    }
}

/// The nixdex multi-tool.
#[derive(Debug, clap::Subcommand)]
enum Cmd {
    /// Search package attributes and descriptions.
    Search(SearchOpts),
    /// Show metadata for a single attribute.
    Info(InfoOpts),
    /// Show version history for a package attribute.
    History(HistoryOpts),
    /// Search NixOS module options.
    Options(OptionsOpts),
    /// Print database statistics and sidecar status.
    Stats(StatsOpts),
    /// Generate shell completions.
    Completions(CompletionsOpts),
    /// Generate manual pages (hidden; used by packaging).
    #[command(hide = true)]
    GenerateMan(GenerateManOpts),
    /// Generate shell completion files (hidden; used by packaging).
    #[command(hide = true)]
    GenerateCompletions(GenerateCompletionsOpts),
    /// Build a nixdex database (alias for `nix-index`).
    Index(index::Args),
    /// Find files in nixpkgs packages (alias for `nix-locate`).
    Locate(locate::Opts),
    /// Find the package that provides a command (similar to `which`).
    Which(WhichOpts),
    /// Download the latest prebuilt index.
    Update(UpdateOpts),
    /// Generate sidecar indexes for an existing `files` database.
    GenerateSidecars(GenerateSidecarsOpts),
    /// Check which sidecars need rebuilding after a database update.
    SidecarDiff(SidecarDiffOpts),
    /// Print a command-not-found hint for a missing command.
    CommandNotFound(CommandNotFoundOpts),
    /// Run the interactive TUI.
    Tui(tui::TuiOpts),
    /// Run the background daemon (alias for `nixdex-daemon`).
    Daemon(DaemonOpts),
}

/// Search package attributes and descriptions.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct SearchOpts {
    /// Pattern for which to search.
    ///
    /// Multiple arguments are joined with spaces, so `nixdex search claude code`
    /// is equivalent to `nixdex search "claude code"`.
    #[arg(value_name = "PATTERN", num_args = 1..)]
    pattern: Vec<String>,

    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,

    /// Treat PATTERN as regex instead of literal text.
    #[arg(short, long)]
    regex: bool,

    /// Match PATTERN with case sensitivity.
    #[arg(long)]
    case_sensitive: bool,

    /// Match the whole field instead of a substring.
    #[arg(long)]
    exact: bool,

    /// Use fuzzy matching with relevance scoring (skim v2 algorithm).
    ///
    /// This ranks results by how well the pattern matches the selected field(s)
    /// and cannot be combined with `--regex` or `--exact`.
    #[arg(long, conflicts_with_all = ["regex", "exact"])]
    fuzzy: bool,

    /// Which fields to search.
    #[arg(short, long, value_enum, default_value_t = SearchField::Both)]
    field: SearchField,

    /// Sort results by attr, name, or main-program. Append `-desc` for descending order.
    #[arg(long, value_enum, default_value_t = SearchSort::None)]
    sort: SearchSort,

    /// Only print attribute paths.
    #[arg(long)]
    name_only: bool,

    /// Maximum number of results to print.
    #[arg(short, long)]
    limit: Option<usize>,

    /// Print the number of matches instead of the matches themselves.
    #[arg(long)]
    count: bool,

    /// Print results as NDJSON instead of the default tabular format.
    #[arg(long)]
    json: bool,

    /// Stream results as they are found, flushing after each line.
    #[arg(long)]
    stream: bool,

    /// Output format.
    #[arg(long, value_enum, default_value_t = OutputFormat::Table)]
    format: OutputFormat,

    /// Whether to use colors in output.
    #[arg(long, value_enum, default_value = "auto")]
    color: Color,

    /// Alias for `--color=never`.
    #[arg(long)]
    no_color: bool,

    /// Exclude results containing PATTERN as a literal substring.
    #[arg(long)]
    exclude: Option<String>,

    /// Exclude results matching REGEX pattern.
    #[arg(long)]
    exclude_regex: Option<String>,

    /// Reverse the sort order.
    #[arg(long)]
    reverse: bool,
}

/// Output format for search results.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum OutputFormat {
    /// Human-readable tabular format.
    Table,
    /// NDJSON (one JSON object per line).
    Ndjson,
    /// CSV format.
    Csv,
    /// YAML format.
    Yaml,
}

/// Show metadata for a single package attribute.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct InfoOpts {
    /// Attribute path to look up.
    #[arg(value_name = "ATTR")]
    attr: String,

    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,

    /// Print the result as JSON.
    #[arg(long)]
    json: bool,
}

/// Show version history for a package attribute.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct HistoryOpts {
    /// Attribute path to look up.
    #[arg(value_name = "ATTR")]
    attr: String,

    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,

    /// Print the result as JSON.
    #[arg(long)]
    json: bool,
}

/// Search NixOS module options.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct OptionsOpts {
    /// Search pattern.
    ///
    /// Multiple arguments are joined with spaces, so `nixdex options claude code`
    /// is equivalent to `nixdex options "claude code"`.
    #[arg(value_name = "PATTERN", num_args = 1..)]
    pattern: Vec<String>,

    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,

    /// Match case-sensitively.
    #[arg(long)]
    case_sensitive: bool,

    /// Maximum number of results.
    #[arg(short, long)]
    limit: Option<usize>,

    /// Print the result as JSON.
    #[arg(long)]
    json: bool,
}

/// Options for `nixdex stats`.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct StatsOpts {
    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,

    /// Print the statistics as JSON.
    #[arg(long)]
    json: bool,
}

/// Generate shell completions for `nixdex`.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct CompletionsOpts {
    /// Shell for which to generate completions.
    #[arg(value_enum)]
    shell: Shell,
}

/// Generate manual pages for nixdex, nix-index, and nix-locate.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct GenerateManOpts {
    /// Directory to write the generated `*.1` files to.
    #[arg(value_name = "DIR")]
    out_dir: PathBuf,
}

/// Generate shell completion files for nixdex, nix-index, and nix-locate.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct GenerateCompletionsOpts {
    /// Shell for which to generate completions.
    #[arg(value_enum)]
    shell: Shell,

    /// Directory to write the completion files to.
    #[arg(value_name = "DIR")]
    out_dir: PathBuf,
}

/// Options for `nixdex which`.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct WhichOpts {
    /// Command to locate (e.g. `hello` or `/bin/hello`).
    #[arg(value_name = "COMMAND")]
    cmd: String,

    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,

    /// Print all matching packages instead of the first one.
    #[arg(long)]
    all: bool,

    /// Print the result(s) as JSON.
    #[arg(long)]
    json: bool,

    /// Print one bare `attr.output` per line (compatible with the legacy
    /// `nix-locate --minimal` output used by the command-not-found hook).
    #[arg(long)]
    minimal: bool,
}

/// Options for `nixdex update`.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct UpdateOpts {
    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,

    /// Release URL pattern for nix-index-database.
    #[arg(
        long,
        default_value = "https://github.com/nix-community/nix-index-database/releases/latest/download"
    )]
    release_url: String,

    /// Architecture identifier (e.g., x86_64-linux).
    #[arg(long, default_value_t = nixdex_core::prebuilt::default_architecture())]
    architecture: String,

    /// Download the `-small` prebuilt variant.
    #[arg(long)]
    small: bool,

    /// Maximum concurrent connections used to download the prebuilt index.
    #[arg(long, default_value_t = nixdex_core::prebuilt::DEFAULT_MAX_CONNECTIONS)]
    max_connections: usize,
}

/// Options for `nixdex generate-sidecars`.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct GenerateSidecarsOpts {
    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,
}

/// Options for `nixdex sidecar diff`.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct SidecarDiffOpts {
    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,
}

/// Options for `nixdex command-not-found`.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct CommandNotFoundOpts {
    /// Missing command to look up.
    #[arg(value_name = "COMMAND")]
    cmd: String,

    /// Arguments to pass to the command when --auto-install or --auto-run succeeds.
    #[arg(value_name = "ARGS", num_args = 0.., allow_hyphen_values = true)]
    args: Vec<String>,

    /// Directory where the index is stored.
    #[arg(short, long = "db", default_value = default_db_dir(), env = "NIX_INDEX_DATABASE")]
    database: PathBuf,

    /// Automatically install the package and re-execute the command.
    #[arg(long)]
    auto_install: bool,

    /// Run the command once from the package without installing.
    #[arg(long)]
    auto_run: bool,

    /// Interactively prompt for a provider and run the command once without installing.
    #[arg(short = 'i', long)]
    interactive: bool,

    /// Output the suggestion as JSON.
    #[arg(long)]
    json: bool,
}

/// Options for running the background daemon.
#[derive(Debug, Parser)]
#[command(author, about, version)]
struct DaemonOpts {
    /// Release URL pattern for nix-index-database.
    #[arg(
        long,
        default_value = "https://github.com/nix-community/nix-index-database/releases/latest/download"
    )]
    release_url: String,

    /// Architecture identifier (e.g., x86_64-linux).
    #[arg(long, default_value_t = nixdex_core::prebuilt::default_architecture())]
    architecture: String,

    /// Use the -small variant of the prebuilt index.
    #[arg(long)]
    small: bool,

    /// Maximum concurrent connections used to download the prebuilt index.
    #[arg(long, default_value_t = nixdex_core::prebuilt::DEFAULT_MAX_CONNECTIONS)]
    max_connections: usize,

    /// Cache directory for prebuilt indexes.
    #[arg(long)]
    cache_dir: Option<PathBuf>,

    /// Refresh interval in seconds.
    #[arg(long, default_value = "3600", value_parser = clap::value_parser!(u64).range(1..))]
    interval: u64,

    /// HTTP server listen address.
    #[arg(long, default_value = "127.0.0.1:3750")]
    http_addr: String,

    /// Serve an existing local index directory instead of downloading a prebuilt index.
    #[arg(long)]
    database: Option<PathBuf>,

    /// Bearer token required for `POST /reload` when not bound to loopback.
    /// If unset, `/reload` is only accepted from loopback addresses.
    #[arg(long, env = "NIXDEX_ADMIN_TOKEN")]
    admin_token: Option<String>,

    /// How aggressively secondary indexes are loaded. `resident` (default)
    /// builds all secondary indexes eagerly at startup; `lru` defers the heavy
    /// entry/ngram indexes so first queries fall back to full scans.
    #[arg(long, value_enum, default_value_t = IndexCacheModeArg::Resident)]
    index_cache_mode: IndexCacheModeArg,
}

/// CLI surface for [`nixdex_core::daemon::IndexCacheMode`].
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum IndexCacheModeArg {
    /// Build all secondary indexes eagerly at startup.
    Resident,
    /// Defer the heavy entry/ngram indexes.
    Lru,
}

impl From<IndexCacheModeArg> for nixdex_core::daemon::IndexCacheMode {
    fn from(value: IndexCacheModeArg) -> Self {
        match value {
            IndexCacheModeArg::Resident => Self::Resident,
            IndexCacheModeArg::Lru => Self::Lru,
        }
    }
}

fn run_search(opts: SearchOpts) -> color_eyre::Result<()> {
    let sidecar = opts.database.join("packages.json");
    if !sidecar.exists() {
        color_eyre::eyre::bail!(
            "no package metadata sidecar found at {}. Run `nix-index` first.",
            sidecar.display()
        );
    }

    let db = SearchDb::open(&sidecar).wrap_err("failed to load package metadata sidecar")?;

    let pattern = opts.pattern.join(" ");

    // Exclusion and `--reverse` both run after the search, so letting the search
    // apply `--limit` would spend the budget on the wrong rows. Exclusion drops
    // rows the limit already paid for: a limit of 10 with 3 excluded rows
    // returned 7 results and undercounted `--count`. `--reverse` is worse -- the
    // search truncates to the first N of the sort, so `--sort attr --reverse
    // --limit 2` returned the two lowest attrs, not the two highest. When either
    // is set the search runs unbounded and the limit is applied below instead.
    let excluding = opts.exclude.is_some() || opts.exclude_regex.is_some();
    let limit_after_search = excluding || opts.reverse;
    let search_limit = if limit_after_search { None } else { opts.limit };

    let matches = if opts.fuzzy {
        db.search_fuzzy(
            &pattern,
            opts.field,
            opts.case_sensitive,
            opts.sort,
            search_limit,
        )
    } else {
        db.search(
            &pattern,
            opts.regex,
            opts.field,
            opts.case_sensitive,
            opts.exact,
            opts.sort,
            search_limit,
        )
    }
    .wrap_err("search failed")?;

    // `--exclude` is a literal substring match; `--exclude-regex` is a regex.
    // Both are applied independently against the attr, name, and description.
    let exclude_regex = match opts.exclude_regex.as_deref() {
        Some(pat) => Some(
            regex::Regex::new(pat)
                .wrap_err_with(|| format!("invalid exclude-regex pattern: {pat}"))?,
        ),
        None => None,
    };
    let exclude_literal = opts.exclude.as_deref();

    let mut matches: Vec<_> = matches
        .into_iter()
        .filter(|r| {
            let excluded_literal = exclude_literal.is_some_and(|lit| {
                r.attr.contains(lit)
                    || r.name.contains(lit)
                    || r.description.as_deref().is_some_and(|d| d.contains(lit))
            });
            let excluded_regex = exclude_regex.as_ref().is_some_and(|re| {
                re.is_match(&r.attr)
                    || re.is_match(&r.name)
                    || r.description.as_deref().is_some_and(|d| re.is_match(d))
            });
            !excluded_literal && !excluded_regex
        })
        .collect();

    // `--reverse` inverts the requested sort order (or the natural order when no
    // `--sort` is given) rather than replacing it.
    if opts.reverse {
        matches.reverse();
    }

    // Apply the limit the search was not allowed to apply. Truncating after the
    // reverse keeps `--limit` meaning "the first N of what you asked to see".
    if limit_after_search && let Some(limit) = opts.limit {
        matches.truncate(limit);
    }

    if opts.count {
        println!("{}", matches.len());
        return Ok(());
    }

    let use_color = if opts.no_color {
        false
    } else {
        opts.color.use_color()
    };

    output_search_results(&matches, &opts, use_color)
}

/// Flushes after a record when `--stream` is set.
///
/// The flag promises a flush after every result for every format, not only the
/// table one: the structured formats are the ones most likely to be piped.
fn flush_if_streaming(out: &mut impl Write, stream: bool) -> color_eyre::Result<()> {
    if stream {
        out.flush().wrap_err("failed to flush stdout")?;
    }
    Ok(())
}

fn output_search_results(
    matches: &[&nixdex_core::nixpkgs::PackageMeta],
    opts: &SearchOpts,
    use_color: bool,
) -> color_eyre::Result<()> {
    // `--json` is shorthand for `--format ndjson`. Normalising it here keeps a
    // single serialization path: the table arm carried its own copy of the
    // NDJSON loop, which also returned early and so skipped the flush below.
    let format = if opts.json {
        OutputFormat::Ndjson
    } else {
        opts.format
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    match format {
        OutputFormat::Ndjson => {
            for record in matches {
                let line =
                    sonic_rs::to_string(record).wrap_err("failed to serialize search result")?;
                writeln!(out, "{line}").wrap_err("failed to write search result")?;
                flush_if_streaming(&mut out, opts.stream)?;
            }
        }
        OutputFormat::Csv => {
            writeln!(out, "attr,name,description,main_program")
                .wrap_err("failed to write search result")?;
            for record in matches {
                let desc = record.description.as_deref().map_or("", |d| d);
                let main = record.main_program.as_deref().map_or("", |m| m);
                writeln!(
                    out,
                    "{},{},{},{}",
                    csv_escape(&record.attr),
                    csv_escape(&record.name),
                    csv_escape(desc),
                    csv_escape(main),
                )
                .wrap_err("failed to write search result")?;
                flush_if_streaming(&mut out, opts.stream)?;
            }
        }
        OutputFormat::Yaml => {
            for record in matches {
                let doc = yaml_document(record)?;
                write!(out, "{doc}").wrap_err("failed to write search result")?;
                flush_if_streaming(&mut out, opts.stream)?;
            }
        }
        OutputFormat::Table => {
            for record in matches {
                let desc = record.description.as_deref().map_or("\u{2014}", |d| d);
                if opts.name_only {
                    writeln!(out, "{}", record.attr)
                } else if use_color {
                    writeln!(
                        out,
                        "{}\t{}\t{}",
                        colored(record.attr.as_str(), "1;32"),
                        colored(record.name.as_str(), "1"),
                        desc
                    )
                } else {
                    writeln!(out, "{}\t{}\t{}", record.attr, record.name, desc)
                }
                .wrap_err("failed to write search result")?;
                flush_if_streaming(&mut out, opts.stream)?;
            }
        }
    }
    Ok(())
}

/// Render one search result as a YAML document, with its `---` head marker.
///
/// Results were serialized one after another with no separator, so more than
/// one produced a single document with every key repeated -- not a valid YAML
/// stream. Each record is its own document now, which is what a reader
/// consuming `--format yaml` expects.
fn yaml_document<T: serde::Serialize>(record: &T) -> color_eyre::Result<String> {
    let body =
        serde_norway::to_string(record).wrap_err("failed to serialize search result as YAML")?;
    Ok(format!("---\n{body}"))
}

fn run_info(opts: InfoOpts) -> color_eyre::Result<()> {
    let sidecar = opts.database.join("packages.json");
    if !sidecar.exists() {
        color_eyre::eyre::bail!(
            "no package metadata sidecar found at {}. Run `nix-index` first.",
            sidecar.display()
        );
    }

    let db = SearchDb::open(&sidecar).wrap_err("failed to load package metadata sidecar")?;
    let matches = db
        .search(
            &opts.attr,
            false,
            SearchField::Attr,
            true,
            true,
            SearchSort::None,
            None,
        )
        .wrap_err("lookup failed")?;

    let Some(record) = matches.first() else {
        color_eyre::eyre::bail!("no package found with attr {}", opts.attr);
    };

    if opts.json {
        println!(
            "{}",
            sonic_rs::to_string(record).wrap_err("failed to serialize package info")?
        );
    } else {
        let desc = record.description.as_deref().map_or("—", |d| d);
        let main = record.main_program.as_deref().map_or("—", |m| m);
        println!("{}", record.attr);
        println!("  name:          {}", record.name);
        println!("  description:   {}", desc);
        println!("  main_program:  {}", main);
    }

    Ok(())
}

fn run_history(opts: HistoryOpts) -> color_eyre::Result<()> {
    let history_file = opts.database.join("files.history");
    if !history_file.exists() {
        color_eyre::eyre::bail!(
            "no version history sidecar found at {}. Run `nixdex update` to fetch it; \
             local indexing does not produce this sidecar.",
            history_file.display()
        );
    }

    let db = HistoryDb::open(&opts.database).wrap_err("failed to load history sidecar")?;
    let versions = db.lookup_attr(&opts.attr);

    if versions.is_empty() {
        color_eyre::eyre::bail!("no version history found for attr {}", opts.attr);
    }

    if opts.json {
        println!(
            "{}",
            sonic_rs::to_string(&versions).wrap_err("failed to serialize history")?
        );
    } else {
        println!("{}:", opts.attr);
        for entry in &versions {
            println!("  {}  {}  {}", entry.version, entry.commit, entry.date);
        }
    }

    Ok(())
}

fn run_options(opts: OptionsOpts) -> color_eyre::Result<()> {
    let options_file = opts.database.join("files.options");
    if !options_file.exists() {
        color_eyre::eyre::bail!(
            "no options sidecar found at {}. Run `nixdex update` to fetch it; \
             local indexing does not produce this sidecar.",
            options_file.display()
        );
    }

    let db = OptionsDb::open(&opts.database).wrap_err("failed to load options sidecar")?;
    let pattern = opts.pattern.join(" ");
    let mut results = db.search(&pattern, opts.case_sensitive);

    if let Some(limit) = opts.limit {
        results.truncate(limit);
    }

    if opts.json {
        println!(
            "{}",
            sonic_rs::to_string(&results).wrap_err("failed to serialize options results")?
        );
    } else {
        for record in &results {
            println!("{}:", record.attr);
            println!("  type: {}", record.r#type);
            println!("  description: {}", record.description);
            if let Some(default) = &record.default {
                println!("  default: {default}");
            }
            if let Some(example) = &record.example {
                println!("  example: {example}");
            }
        }
    }

    Ok(())
}

fn run_stats(opts: StatsOpts) -> color_eyre::Result<()> {
    let files = opts.database.join("files");
    if !files.is_file() {
        color_eyre::eyre::bail!("no database found at {}", files.display());
    }

    let reader = nixdex_core::database::Reader::open(&files)
        .wrap_err_with(|| format!("failed to open index at {}", files.display()))?;

    let file_size = std::fs::metadata(&files)?.len();
    let package_count = reader.package_count();

    let sidecar_names = [
        "files.basename.fst",
        "files.basename.postings",
        "files.basename.names",
        "files.packages.names",
        "files.path.fst",
        "files.path.postings",
        "files.attrs",
        "files.history",
        "files.options",
        "packages.json",
    ];
    let mut sidecar_sizes = std::collections::BTreeMap::new();
    for name in sidecar_names {
        let path = opts.database.join(name);
        let size = if path.is_file() {
            Some(std::fs::metadata(&path)?.len())
        } else {
            None
        };
        sidecar_sizes.insert(name, size);
    }

    if opts.json {
        #[derive(serde::Serialize)]
        struct StatsJson {
            version: u64,
            files_size: u64,
            package_count: Option<usize>,
            sidecars: std::collections::BTreeMap<&'static str, Option<u64>>,
        }
        let stats = StatsJson {
            version: reader.version(),
            files_size: file_size,
            package_count,
            sidecars: sidecar_sizes,
        };
        println!(
            "{}",
            sonic_rs::to_string(&stats).wrap_err("failed to serialize stats")?
        );
    } else {
        println!("database: {}", opts.database.display());
        println!("files: {} bytes (version {})", file_size, reader.version());
        if let Some(count) = package_count {
            println!("packages: {count}");
        } else {
            println!("packages: unknown");
        }
        println!("sidecars:");
        for (name, size) in sidecar_sizes {
            match size {
                Some(s) => println!("  {name}: {s} bytes"),
                None => println!("  {name}: missing"),
            }
        }
    }
    Ok(())
}

fn run_which(opts: WhichOpts) -> color_eyre::Result<()> {
    let providers = find_command_providers(&opts.cmd, &opts.database)?;
    let Some(first) = providers.first() else {
        color_eyre::eyre::bail!("no package found for command '{}'", opts.cmd);
    };

    if opts.minimal {
        let fmt =
            |sp: &nixdex_core::StorePath| format!("{}.{}", sp.origin().attr, sp.origin().output);
        if opts.all {
            for provider in &providers {
                println!("{}", fmt(provider));
            }
        } else {
            println!("{}", fmt(first));
        }
        return Ok(());
    }

    if opts.json {
        let output = if opts.all {
            sonic_rs::to_string(&providers)
        } else {
            sonic_rs::to_string(first)
        }
        .wrap_err("failed to serialize which result")?;
        println!("{output}");
        return Ok(());
    }

    if opts.all {
        for provider in &providers {
            println!("{}", format_which_attr(provider));
        }
    } else {
        println!("{}", format_which_attr(first));
    }
    Ok(())
}

fn format_which_attr(store_path: &nixdex_core::StorePath) -> String {
    let mut attr = format!(
        "{}.{}",
        store_path.origin().attr,
        store_path.origin().output
    );
    if !store_path.origin().toplevel {
        attr = format!("({attr})");
    }
    attr
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Rejects a release URL that would fetch index data over plaintext HTTP.
///
/// A downloaded sidecar is checked against a published SHA-256 before it is
/// installed, but that digest is fetched from the same server as the artifact,
/// so it only catches a mirror or a corrupted transfer. Anyone able to rewrite
/// the response can rewrite the digest with it, which makes transport security
/// the part that stops a MITM. Loopback stays allowed so a local mirror or a
/// test server still works.
fn validate_release_url(url: &str) -> color_eyre::Result<()> {
    let rest = match url.split_once("://") {
        Some(("https", _)) => return Ok(()),
        Some(("http", rest)) => rest,
        _ => return Err(color_eyre::eyre::eyre!("release URL must use https: {url}")),
    };
    let host = rest.split(['/', ':']).next();
    if matches!(host, Some("localhost" | "127.0.0.1" | "::1" | "[::1]")) {
        return Ok(());
    }
    Err(color_eyre::eyre::eyre!(
        "release URL must use https (plaintext http is only allowed for loopback): {url}"
    ))
}

async fn run_update(opts: UpdateOpts) -> color_eyre::Result<()> {
    validate_release_url(&opts.release_url)?;
    let config = nixdex_core::prebuilt::PrebuiltConfig {
        release_url: opts.release_url,
        architecture: opts.architecture,
        small: opts.small,
        cache_dir: opts.database.clone(),
        refresh_interval: std::time::Duration::ZERO,
        max_connections: opts.max_connections,
    };
    let dest = opts.database.join("files");

    nixdex_core::prebuilt::download_to(&config, &dest)
        .await
        .wrap_err("failed to download prebuilt index")?;

    let stale = download_sidecars(&config, &opts.database).await;

    println!("updated index at {}", opts.database.display());
    // A sidecar download failure leaves the previous file in place. Reporting a
    // clean update anyway let `nixdex history` and `nixdex options` keep
    // answering from data that describes an older release, with no sign that
    // the refresh had partly failed.
    if !stale.is_empty() {
        println!(
            "warning: kept the existing {} sidecar; it may describe an older release. \
             Re-run `nixdex update` to refresh it.",
            stale.join(" and ")
        );
    }
    Ok(())
}

/// Downloads the optional sidecars, returning the names of those that failed
/// while an older copy is still on disk.
async fn download_sidecars(
    config: &nixdex_core::prebuilt::PrebuiltConfig,
    dest_dir: &std::path::Path,
) -> Vec<&'static str> {
    let mut stale = Vec::new();
    let attempts = [
        (
            download_history_sidecar(config, dest_dir).await,
            "history",
            nixdex_history::HISTORY_FILE,
        ),
        (
            download_options_sidecar(config, dest_dir).await,
            "options",
            nixdex_options::OPTIONS_FILE,
        ),
    ];
    for (result, name, file) in attempts {
        if let Err(err) = result {
            tracing::warn!(error = %err, "failed to download {} sidecar", name);
            if dest_dir.join(file).exists() {
                stale.push(name);
            }
        }
    }
    stale
}

const MAX_SIDECAR_RETRIES: usize = 3;

async fn download_history_sidecar(
    config: &nixdex_core::prebuilt::PrebuiltConfig,
    dest_dir: &std::path::Path,
) -> color_eyre::Result<()> {
    let filename = if config.small {
        format!("index-{}-small.history", config.architecture)
    } else {
        format!("index-{}.history", config.architecture)
    };
    let url = format!("{}/{}", config.release_url, filename);
    let dest = dest_dir.join(nixdex_history::HISTORY_FILE);
    let max_bytes = nixdex_history::MAX_HISTORY_BYTES;
    download_sidecar_with_retry(
        &url,
        &dest,
        nixdex_history::HISTORY_MAGIC,
        max_bytes,
        "history",
    )
    .await
}

async fn download_options_sidecar(
    config: &nixdex_core::prebuilt::PrebuiltConfig,
    dest_dir: &std::path::Path,
) -> color_eyre::Result<()> {
    let filename = if config.small {
        format!("index-{}-small.options", config.architecture)
    } else {
        format!("index-{}.options", config.architecture)
    };
    let url = format!("{}/{}", config.release_url, filename);
    let dest = dest_dir.join(nixdex_options::OPTIONS_FILE);
    let max_bytes = nixdex_options::MAX_OPTIONS_BYTES;
    download_sidecar_with_retry(
        &url,
        &dest,
        nixdex_options::OPTIONS_MAGIC,
        max_bytes,
        "options",
    )
    .await
}

async fn download_sidecar_with_retry(
    url: &str,
    dest: &std::path::Path,
    expected_magic: &[u8],
    max_bytes: usize,
    name: &str,
) -> color_eyre::Result<()> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("nixdex/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .wrap_err("failed to build HTTP client")?;

    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let temp_path = sidecar_temp_path(dest);
    retry_sidecar_download(
        &client,
        url,
        &temp_path,
        dest,
        expected_magic,
        max_bytes,
        name,
    )
    .await
}

fn sidecar_temp_path(dest: &std::path::Path) -> std::path::PathBuf {
    let ext = dest
        .extension()
        .map_or_else(String::new, |e| e.to_string_lossy().to_string());
    dest.with_extension(format!("{ext}.tmp"))
}

async fn retry_sidecar_download(
    client: &reqwest::Client,
    url: &str,
    temp_path: &std::path::Path,
    dest: &std::path::Path,
    expected_magic: &[u8],
    max_bytes: usize,
    name: &str,
) -> color_eyre::Result<()> {
    let mut last_err = None;
    for attempt in 1..=MAX_SIDECAR_RETRIES {
        match attempt_sidecar_download(
            client,
            url,
            temp_path,
            dest,
            expected_magic,
            max_bytes,
            name,
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(err) => {
                tracing::warn!(error = %err, attempt, "failed to download {} sidecar", name);
                last_err = Some(err);
                if attempt < MAX_SIDECAR_RETRIES {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        }
    }

    discard_partial_sidecar(temp_path, name).await;

    match last_err {
        Some(err) => Err(err),
        None => Err(color_eyre::eyre::eyre!(
            "failed to download {} sidecar after {MAX_SIDECAR_RETRIES} attempts",
            name
        )),
    }
}

/// Downloads the sidecar once and moves it into place.
///
/// A failed rename is retried alongside a failed download: both leave the
/// destination untouched, so the next attempt starts from the same state.
async fn attempt_sidecar_download(
    client: &reqwest::Client,
    url: &str,
    temp_path: &std::path::Path,
    dest: &std::path::Path,
    expected_magic: &[u8],
    max_bytes: usize,
    name: &str,
) -> color_eyre::Result<()> {
    download_sidecar_once(client, url, temp_path, expected_magic, max_bytes, name).await?;
    finalize_sidecar_download(temp_path, dest, name).await
}

/// Removes the partial download left by a failed attempt.
///
/// Every attempt failed, so the bytes on disk are worthless. Leaving them
/// behind put a stray `files.history.tmp` / `files.options.tmp` in the database
/// directory that nothing ever cleaned up.
async fn discard_partial_sidecar(temp_path: &std::path::Path, name: &str) {
    match tokio::fs::remove_file(temp_path).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(
                error = %err,
                path = %temp_path.display(),
                "failed to remove the partial {} sidecar",
                name
            );
        }
    }
}

async fn finalize_sidecar_download(
    temp_path: &std::path::Path,
    dest: &std::path::Path,
    name: &str,
) -> color_eyre::Result<()> {
    tokio::fs::rename(temp_path, dest)
        .await
        .inspect_err(|err| {
            tracing::warn!(error = %err, "failed to atomically rename {} sidecar", name);
        })
        .wrap_err_with(|| format!("failed to rename {name} sidecar"))?;
    tracing::info!(path = %dest.display(), "downloaded {} sidecar", name);
    Ok(())
}

/// Longest `.sha256` body accepted. A sha256sum line is 64 hex digits plus a
/// separator and a file name; anything much larger is not a checksum file.
const MAX_CHECKSUM_BYTES: usize = 4096;

/// Parse the digest out of a `.sha256` file.
///
/// Accepts both the bare 64-hex-digit form and GNU `sha256sum` output
/// (`<hex>  <name>`), which is what release tooling usually publishes.
fn parse_sha256_hex(text: &str) -> color_eyre::Result<[u8; 32]> {
    let field = text
        .split_whitespace()
        .next()
        .ok_or_else(|| color_eyre::eyre::eyre!("checksum file is empty"))?;
    if field.len() != 64 {
        return Err(color_eyre::eyre::eyre!(
            "checksum must be 64 hex digits, got {} characters",
            field.len()
        ));
    }
    let mut digest = [0u8; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        let pair = field
            .get(i * 2..i * 2 + 2)
            .ok_or_else(|| color_eyre::eyre::eyre!("checksum is not valid hex"))?;
        *byte = u8::from_str_radix(pair, 16)
            .map_err(|_| color_eyre::eyre::eyre!("checksum is not valid hex"))?;
    }
    Ok(digest)
}

/// Fetch the published SHA-256 for a sidecar.
///
/// The digest lives next to the artifact as `<url>.sha256`. A missing or
/// malformed checksum is an error, not a reason to skip the check: accepting
/// the bytes anyway would make the whole verification optional for whoever
/// controls the server.
async fn fetch_expected_digest(
    client: &reqwest::Client,
    url: &str,
    name: &str,
) -> color_eyre::Result<[u8; 32]> {
    let checksum_url = format!("{url}.sha256");
    let response = client
        .get(&checksum_url)
        .send()
        .await
        .wrap_err_with(|| format!("failed to download {name} sidecar checksum"))?;
    if !response.status().is_success() {
        return Err(color_eyre::eyre::eyre!(
            "failed to download {} sidecar checksum: HTTP {}",
            name,
            response.status()
        ));
    }
    // Cap before buffering. `Response::bytes` reads the whole body first, so a
    // host serving a large `.sha256` used to drive an allocation of that size
    // and only then fail the length check.
    let bytes = read_body_capped(
        response,
        MAX_CHECKSUM_BYTES,
        &format!("{name} sidecar checksum"),
    )
    .await?;
    let text = std::str::from_utf8(&bytes)
        .wrap_err_with(|| format!("{name} sidecar checksum is not text"))?;
    parse_sha256_hex(text).wrap_err_with(|| format!("invalid checksum for the {name} sidecar"))
}

/// Read a response body, refusing one larger than `max_bytes`.
///
/// The cap is applied twice: `Content-Length` is rejected up front when the
/// server sends one, and the body is then read in chunks so a server that
/// omits or understates the header still cannot drive an unbounded
/// allocation. `label` names the thing being downloaded, for the error text.
async fn read_body_capped(
    response: reqwest::Response,
    max_bytes: usize,
    label: &str,
) -> color_eyre::Result<Vec<u8>> {
    use futures_util::StreamExt;

    // `content_length` is a u64 and the cap a usize, so the header is
    // narrowed rather than cast: a length that does not fit in a `usize`
    // cannot fit under the cap either, so it counts as too large.
    if let Some(content_length) = response.content_length()
        && usize::try_from(content_length)
            .ok()
            .is_none_or(|length| length > max_bytes)
    {
        return Err(color_eyre::eyre::eyre!(
            "{} too large: Content-Length {} bytes exceeds limit of {} bytes",
            label,
            content_length,
            max_bytes
        ));
    }

    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.wrap_err_with(|| format!("failed to read {label}"))?;
        if bytes.len() + chunk.len() > max_bytes {
            return Err(color_eyre::eyre::eyre!(
                "{} too large: exceeds {} bytes during streaming",
                label,
                max_bytes
            ));
        }
        bytes.extend_from_slice(&chunk);
    }

    Ok(bytes)
}

/// Compare a sidecar body against its published digest.
///
/// This catches a mirror or CDN serving different bytes than the release, and
/// a truncated or corrupted transfer. It is not a signature: it does not help
/// if the release host itself is compromised, because the digest comes from
/// that same host. Signing the digest is the fix for that, and needs a key
/// distribution story this CLI does not have yet.
fn verify_sha256(bytes: &[u8], expected: &[u8; 32], name: &str) -> color_eyre::Result<()> {
    use sha2::Digest;
    use subtle::ConstantTimeEq;

    let actual = sha2::Sha256::digest(bytes);
    if actual.ct_eq(expected).into() {
        return Ok(());
    }
    Err(color_eyre::eyre::eyre!(
        "{name} sidecar checksum mismatch: refusing to install the download"
    ))
}

async fn download_sidecar_once(
    client: &reqwest::Client,
    url: &str,
    temp_path: &std::path::Path,
    expected_magic: &[u8],
    max_bytes: usize,
    name: &str,
) -> color_eyre::Result<()> {
    let response = client
        .get(url)
        .send()
        .await
        .wrap_err_with(|| format!("failed to download {name} sidecar"))?;

    if !response.status().is_success() {
        return Err(color_eyre::eyre::eyre!(
            "failed to download {} sidecar: HTTP {}",
            name,
            response.status()
        ));
    }

    let bytes = read_body_capped(response, max_bytes, &format!("{name} sidecar")).await?;

    let magic_slice = match bytes.get(..expected_magic.len()) {
        Some(slice) => slice,
        None => &[],
    };
    if bytes.len() < expected_magic.len() || magic_slice != expected_magic {
        return Err(color_eyre::eyre::eyre!(
            "{} sidecar magic mismatch: expected {:?}, got {:?}",
            name,
            expected_magic,
            magic_slice
        ));
    }

    // Verify the published digest before anything touches the disk, so a
    // mismatched download never becomes a file another process could pick up.
    let expected = fetch_expected_digest(client, url, name).await?;
    verify_sha256(&bytes, &expected, name)?;

    tokio::fs::write(temp_path, &bytes)
        .await
        .wrap_err_with(|| format!("failed to write {name} sidecar to temp file"))?;

    Ok(())
}

fn run_generate_sidecars(opts: GenerateSidecarsOpts) -> color_eyre::Result<()> {
    let files = opts.database.join("files");
    nixdex_core::generate_sidecars(&files)
        .wrap_err_with(|| format!("failed to generate sidecars for {}", files.display()))?;
    println!("generated sidecars for {}", opts.database.display());
    Ok(())
}

fn run_sidecar_diff(opts: SidecarDiffOpts) -> color_eyre::Result<()> {
    let files = opts.database.join("files");
    let diff = nixdex_core::sidecar_diff(&files)
        .wrap_err_with(|| format!("failed to check sidecar diff for {}", files.display()))?;

    match diff {
        None => {
            println!("no stored frame hashes found; full sidecar rebuild needed");
        }
        Some(changed) if changed.is_empty() => {
            println!("all sidecars are up to date");
        }
        Some(changed) => {
            println!("{} frame(s) need sidecar rebuild:", changed.len());
            for idx in changed {
                println!("  frame {idx}");
            }
        }
    }

    Ok(())
}

fn find_command_providers(
    cmd: &str,
    db_dir: &std::path::Path,
) -> color_eyre::Result<Vec<nixdex_core::StorePath>> {
    let command = match std::path::Path::new(cmd)
        .file_name()
        .and_then(|s| s.to_str())
    {
        Some(name) => name,
        None => cmd,
    };

    // Prefer a running daemon for a sub-millisecond response.
    if let Some(providers) = daemon_command_lookup(command) {
        return Ok(finalize_providers(providers));
    }

    match nixdex_core::command_index::CommandIndex::open(db_dir) {
        Ok(index) => {
            let providers = index
                .lookup_command(command.as_bytes())
                .wrap_err("command index lookup failed")?;
            Ok(finalize_providers(providers))
        }
        Err(nixdex_core::command_index::Error::Missing { .. }) => {
            // Indexes built without the command sidecar fall back to a full scan.
            find_command_providers_scan(cmd, db_dir)
        }
        Err(err) => {
            // Unreadable sidecar: behave as "no providers" rather than failing.
            tracing::warn!(error = %err, "command index unreadable; treating as no providers");
            Ok(Vec::new())
        }
    }
}

/// Convert command providers into `StorePath`s and sort/dedup, preferring
/// top-level packages.
fn finalize_providers(
    providers: Vec<nixdex_core::command_index::CommandProvider>,
) -> Vec<nixdex_core::StorePath> {
    let mut store_paths: Vec<nixdex_core::StorePath> = providers
        .into_iter()
        .map(|p| {
            nixdex_core::StorePath::new(
                String::new(),
                String::new(),
                String::new(),
                nixdex_core::Origin {
                    attr: p.attr,
                    output: p.output,
                    toplevel: p.toplevel,
                    system: None,
                },
            )
        })
        .collect();
    // Prefer top-level packages over non-toplevel matches.
    store_paths.sort_by(|a, b| match (a.origin().toplevel, b.origin().toplevel) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.cmp(b),
    });
    store_paths.dedup();
    store_paths
}

/// Query a running `nixdex-daemon` for command providers over a synchronous
/// HTTP/1.1 connection (no tokio/axum/reqwest dependency, so startup stays
/// well under a millisecond). Returns `None` when no daemon is reachable or the
/// response cannot be parsed, letting the caller fall back to the cold sidecar.
fn daemon_command_lookup(
    command: &str,
) -> Option<Vec<nixdex_core::command_index::CommandProvider>> {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let addr = std::env::var("NIXDEX_DAEMON_ADDR").unwrap_or_else(|_| "127.0.0.1:3750".to_string());
    let mut stream = if let Ok(socket_addr) = addr.parse::<std::net::SocketAddr>() {
        TcpStream::connect_timeout(&socket_addr, std::time::Duration::from_millis(100)).ok()?
    } else {
        TcpStream::connect(addr).ok()?
    };
    stream
        .set_read_timeout(Some(std::time::Duration::from_millis(150)))
        .ok()?;
    stream
        .set_write_timeout(Some(std::time::Duration::from_millis(150)))
        .ok()?;

    let path = format!("/command?name={}", http_query_escape(command));
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nAccept: application/json\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;

    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).ok()?;

    let sep = resp.windows(4).position(|w| w == b"\r\n\r\n")?;
    let body = resp.get(sep + 4..)?;

    let parsed: sonic_rs::Value = sonic_rs::from_slice(body).ok()?;
    use sonic_rs::{JsonContainerTrait, JsonValueTrait};
    let providers = parsed.get("providers")?.as_array()?;

    let mut out = Vec::with_capacity(providers.len());
    for p in providers {
        let attr = p.get("attr")?.as_str()?.to_string();
        let output = p.get("output")?.as_str()?.to_string();
        let toplevel = match p.get("toplevel").and_then(sonic_rs::Value::as_bool) {
            Some(b) => b,
            None => false,
        };
        out.push(nixdex_core::command_index::CommandProvider {
            attr,
            output,
            toplevel,
        });
    }
    Some(out)
}

/// Minimal percent-encoding for an HTTP query parameter.
fn http_query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(b));
            }
            _ => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("%{b:02X}"));
            }
        }
    }
    out
}

/// Full-scan fallback used when the command sidecar is absent.
///
/// This is the original `Reader`-based implementation and is retained only for
/// compatibility with prebuilt indexes that predate the command index.
fn find_command_providers_scan(
    cmd: &str,
    db_dir: &std::path::Path,
) -> color_eyre::Result<Vec<nixdex_core::StorePath>> {
    let files = db_dir.join("files");
    let reader = nixdex_core::database::Reader::open(&files)
        .wrap_err_with(|| format!("failed to open index at {}", files.display()))?;
    let full_path = if cmd.starts_with('/') {
        cmd.to_string()
    } else {
        format!("/bin/{cmd}")
    };
    let pattern = format!("^{}$", regex::escape(&full_path));
    let re = regex::bytes::Regex::new(&pattern).wrap_err("invalid path pattern")?;

    let results = reader
        .search_entries(&re, None, None, None, None)
        .wrap_err("search failed")?;

    let mut providers: Vec<nixdex_core::StorePath> = results
        .into_iter()
        .filter(|(_, entry)| {
            entry.node.is_executable()
                || matches!(entry.node, nixdex_core::files::FileNode::Symlink { .. })
        })
        .map(|(store_path, _)| store_path)
        .collect();

    // Prefer top-level packages over non-toplevel matches.
    providers.sort_by(|a, b| match (a.origin().toplevel, b.origin().toplevel) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.cmp(b),
    });
    providers.dedup();
    Ok(providers)
}

#[allow(clippy::too_many_lines)]
fn run_command_not_found(opts: CommandNotFoundOpts) -> color_eyre::Result<()> {
    let auto_install =
        opts.auto_install || std::env::var("NIX_AUTO_INSTALL").is_ok_and(|v| !v.is_empty());
    let auto_run = opts.auto_run || std::env::var("NIX_AUTO_RUN").is_ok_and(|v| !v.is_empty());
    let interactive =
        opts.interactive || std::env::var("NIX_AUTO_RUN_INTERACTIVE").is_ok_and(|v| !v.is_empty());

    if [auto_install, auto_run, interactive]
        .iter()
        .filter(|&&v| v)
        .count()
        > 1
    {
        color_eyre::eyre::bail!(
            "--auto-install, --auto-run, and --interactive are mutually exclusive"
        );
    }

    let providers = find_command_providers(&opts.cmd, &opts.database)?;
    let comma = comma_available();

    // For execution we only need the command basename; an absolute path like
    // /bin/ls is not present inside the nix shell/profile.
    let exec_cmd = std::path::Path::new(&opts.cmd)
        .file_name()
        .and_then(|s| s.to_str())
        .map_or(opts.cmd.as_str(), |s| s);

    // Helper to get the attribute string for execution (only for top-level providers)
    let provider_attr = |sp: &nixdex_core::StorePath| -> color_eyre::Result<String> {
        if !sp.origin().toplevel {
            color_eyre::eyre::bail!(
                "cannot execute non-top-level provider '{}'",
                format_which_attr(sp)
            );
        }
        Ok(format!("{}.{}", sp.origin().attr, sp.origin().output))
    };

    match providers.as_slice() {
        [] => {
            eprintln!("{}: command not found", opts.cmd);
            std::process::exit(127);
        }
        [single] if interactive => {
            let attr = provider_attr(single)?;
            interactive_run(&[attr], exec_cmd, &opts.args)
        }
        _ if interactive => {
            let attrs: color_eyre::Result<Vec<String>> =
                providers.iter().map(provider_attr).collect();
            interactive_run(&attrs?, exec_cmd, &opts.args)
        }
        [single] if auto_install => {
            let attr = provider_attr(single)?;
            auto_install_and_exec(&attr, exec_cmd, &opts.args)
        }
        [single] if auto_run => {
            let attr = provider_attr(single)?;
            auto_run_command(&attr, exec_cmd, &opts.args)
        }
        [single] if opts.json => {
            let line =
                sonic_rs::to_string(single).wrap_err("failed to serialize command provider")?;
            println!("{line}");
            Ok(())
        }
        [single] => {
            let display = format_which_attr(single);
            eprintln!(
                "The program '{}' is currently not installed. It is provided by the package '{}'.",
                opts.cmd, display
            );
            if let Some(cmd) = comma {
                eprintln!("  Run it without installing: {cmd} {}", opts.cmd);
            }
            std::process::exit(127);
        }
        _ if auto_install || auto_run => {
            eprintln!(
                "The program '{}' is currently not installed. It is provided by several packages; cannot auto-install/run.",
                opts.cmd
            );
            for provider in &providers {
                eprintln!("  {}", format_which_attr(provider));
            }
            std::process::exit(127);
        }
        _ if opts.json => {
            let line = sonic_rs::to_string(&providers).wrap_err("failed to serialize providers")?;
            println!("{line}");
            Ok(())
        }
        _ => {
            eprintln!(
                "The program '{}' is currently not installed. It is provided by the following packages:",
                opts.cmd
            );
            for provider in &providers {
                eprintln!("  {}", format_which_attr(provider));
            }
            if let Some(cmd) = comma {
                eprintln!("  Run one without installing: {cmd} {}", opts.cmd);
            }
            std::process::exit(127);
        }
    }
}

fn nix_profile_manifest() -> Option<PathBuf> {
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join(".local/state"))
        })?;
    let xdg = state_home.join("nix/profile/manifest.json");
    if xdg.is_file() {
        return Some(xdg);
    }
    let classic = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(|h| PathBuf::from(h).join(".nix-profile/manifest.json"))?;
    if classic.is_file() {
        return Some(classic);
    }
    None
}

fn auto_install_and_exec(provider: &str, cmd: &str, args: &[String]) -> color_eyre::Result<()> {
    let uses_nix_profile = nix_profile_manifest().is_some();

    let install_status = if uses_nix_profile {
        std::process::Command::new("nix")
            .args(["profile", "add", &format!("nixpkgs#{provider}")])
            .status()
            .wrap_err_with(|| format!("failed to run 'nix profile add nixpkgs#{provider}'"))?
    } else {
        // nix-env attribute paths do not accept output qualifiers like `.out`,
        // so strip the trailing output component for the legacy installer.
        let nix_env_attr = provider.rsplit_once('.').map_or(provider, |(attr, _)| attr);
        std::process::Command::new("nix-env")
            .args(["-iA", &format!("nixpkgs.{nix_env_attr}")])
            .status()
            .wrap_err_with(|| format!("failed to run 'nix-env -iA nixpkgs.{nix_env_attr}'"))?
    };

    if !install_status.success() {
        color_eyre::eyre::bail!("failed to install package '{provider}'");
    }

    exec_command(cmd, args)
}

fn auto_run_command(provider: &str, cmd: &str, args: &[String]) -> color_eyre::Result<()> {
    let mut command_args = vec![
        String::from("shell"),
        format!("nixpkgs#{provider}"),
        String::from("--command"),
        cmd.to_string(),
    ];
    command_args.extend_from_slice(args);

    let status = std::process::Command::new("nix")
        .args(&command_args)
        .status()
        .wrap_err_with(|| {
            format!("failed to run 'nix shell nixpkgs#{provider} --command {cmd}'")
        })?;

    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    std::process::exit(127);
}

fn interactive_run(providers: &[String], cmd: &str, args: &[String]) -> color_eyre::Result<()> {
    use std::io::Write;

    let provider = match providers {
        [single] => {
            eprint!("The program '{cmd}' is provided by the package '{single}'. Run it? [Y/n]: ");
            std::io::stderr().flush()?;
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            let answer = input.trim().to_lowercase();
            if answer.is_empty() || answer == "y" || answer == "yes" {
                single.as_str()
            } else {
                std::process::exit(127);
            }
        }
        _ => {
            eprintln!("The program '{cmd}' is provided by several packages:");
            for (i, provider) in providers.iter().enumerate() {
                eprintln!("  {}. {provider}", i + 1);
            }
            eprint!("([Y]es | [number] | [n]one): ");
            std::io::stderr().flush()?;
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            let answer = input.trim().to_lowercase();
            if answer.is_empty() || answer == "y" || answer == "yes" {
                providers
                    .first()
                    .map(String::as_str)
                    .ok_or_else(|| color_eyre::eyre::eyre!("no providers to run"))?
            } else if answer == "n" || answer == "none" {
                std::process::exit(127);
            } else if let Ok(index) = answer.parse::<usize>() {
                providers.get(index.saturating_sub(1)).map_or_else(
                    || {
                        eprintln!("invalid selection");
                        std::process::exit(127)
                    },
                    String::as_str,
                )
            } else {
                eprintln!("invalid selection");
                std::process::exit(127);
            }
        }
    };

    auto_run_command(provider, cmd, args)
}

fn exec_command(cmd: &str, args: &[String]) -> color_eyre::Result<()> {
    let status = std::process::Command::new(cmd)
        .args(args)
        .status()
        .wrap_err_with(|| format!("failed to execute '{cmd}'"))?;

    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    std::process::exit(127);
}

fn run_completions(opts: CompletionsOpts) {
    let mut cmd = Opts::command();
    let name = cmd.get_name().to_string();
    generate(opts.shell, &mut cmd, name, &mut std::io::stdout());
}

fn run_generate_man(opts: GenerateManOpts) -> color_eyre::Result<()> {
    std::fs::create_dir_all(&opts.out_dir)
        .wrap_err_with(|| format!("failed to create {}", opts.out_dir.display()))?;

    let nixdex_cmd = Opts::command();
    let nixdex_name = nixdex_cmd.get_name().to_string();
    let pages = [
        (nixdex_name, nixdex_cmd),
        (String::from("nix-index"), index::Args::command()),
        (String::from("nix-locate"), locate::Opts::command()),
    ];

    for (name, cmd) in pages {
        let path = opts.out_dir.join(format!("{name}.1"));
        let file = std::fs::File::create(&path)
            .wrap_err_with(|| format!("failed to create {}", path.display()))?;
        let mut buf = std::io::BufWriter::new(file);
        clap_mangen::Man::new(cmd)
            .render(&mut buf)
            .wrap_err_with(|| format!("failed to render man page for {name}"))?;
    }

    Ok(())
}

fn run_generate_completions(opts: GenerateCompletionsOpts) -> color_eyre::Result<()> {
    std::fs::create_dir_all(&opts.out_dir)
        .wrap_err_with(|| format!("failed to create {}", opts.out_dir.display()))?;

    let pages = [
        (String::from("nixdex"), Opts::command()),
        (String::from("nix-index"), index::Args::command()),
        (String::from("nix-locate"), locate::Opts::command()),
    ];

    for (name, mut cmd) in pages {
        generate_to(opts.shell, &mut cmd, &name, &opts.out_dir)
            .wrap_err_with(|| format!("failed to generate completions for {name}"))?;
    }

    Ok(())
}

async fn run_daemon(opts: DaemonOpts) -> color_eyre::Result<()> {
    let cache_dir = opts
        .cache_dir
        .unwrap_or_else(|| nixdex_core::nixdex_dir().join("prebuilt"));
    let config = nixdex_core::daemon::DaemonConfig {
        prebuilt: nixdex_core::prebuilt::PrebuiltConfig {
            release_url: opts.release_url,
            architecture: opts.architecture,
            small: opts.small,
            cache_dir,
            refresh_interval: std::time::Duration::from_secs(opts.interval),
            max_connections: opts.max_connections,
        },
        http_addr: opts.http_addr,
        local_database: opts.database,
        local_refresh_interval: std::time::Duration::from_secs(opts.interval),
        admin_token: opts.admin_token,
        index_cache_mode: opts.index_cache_mode.into(),
    };

    nixdex_core::daemon::run(&config)
        .await
        .wrap_err("nixdex-daemon failed")?;

    Ok(())
}

fn colored(text: &str, code: &str) -> String {
    format!("\x1b[{code}m{text}\x1b[0m")
}

#[derive(Debug, Parser)]
#[command(name = "nixdex", author, about, version)]
struct Opts {
    #[command(subcommand)]
    cmd: Cmd,
}

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    nixdex_cli::init_telemetry("warn");

    let opts = Opts::parse();

    match opts.cmd {
        Cmd::Search(search_opts) => run_search(search_opts),
        Cmd::Info(info_opts) => run_info(info_opts),
        Cmd::History(history_opts) => run_history(history_opts),
        Cmd::Options(options_opts) => run_options(options_opts),
        Cmd::Stats(stats_opts) => run_stats(stats_opts),
        Cmd::Completions(opts) => {
            run_completions(opts);
            Ok(())
        }
        Cmd::GenerateMan(opts) => run_generate_man(opts),
        Cmd::GenerateCompletions(opts) => run_generate_completions(opts),
        Cmd::Index(index_opts) => index::run(index_opts).await,
        Cmd::Locate(locate_opts) => locate::run(locate_opts).await,
        Cmd::Which(which_opts) => run_which(which_opts),
        Cmd::Update(update_opts) => run_update(update_opts).await,
        Cmd::GenerateSidecars(opts) => run_generate_sidecars(opts),
        Cmd::SidecarDiff(opts) => run_sidecar_diff(opts),
        Cmd::CommandNotFound(opts) => run_command_not_found(opts),
        Cmd::Tui(tui_opts) => {
            tui::run_tui(tui_opts.database).await?;
            Ok(())
        }
        Cmd::Daemon(daemon_opts) => run_daemon(daemon_opts).await,
    }
}

#[cfg(test)]
mod tests {
    use super::validate_release_url;

    #[test]
    fn https_release_urls_are_accepted() {
        assert!(
            validate_release_url("https://github.com/nix-community/nix-index-database/releases")
                .is_ok()
        );
    }

    #[test]
    fn plaintext_http_is_refused_for_a_remote_host() {
        // A sidecar is installed after only a four-byte magic check, so anyone
        // who can rewrite the response chooses its contents.
        let err = validate_release_url("http://example.com/releases")
            .expect_err("plaintext http must be refused");
        assert!(err.to_string().contains("must use https"), "{err}");
    }

    #[test]
    fn plaintext_http_stays_allowed_for_loopback() {
        // The prebuilt download tests serve fixtures from a local HTTP server,
        // and a local mirror is a legitimate use.
        assert!(validate_release_url("http://127.0.0.1:8080/releases").is_ok());
        assert!(validate_release_url("http://localhost:8080/releases").is_ok());
    }

    #[test]
    fn a_url_without_a_scheme_is_refused() {
        assert!(validate_release_url("example.com/releases").is_err());
    }

    /// A multi-result YAML stream needs a `---` head marker per document.
    ///
    /// Without one the documents concatenate into a single document with every
    /// key repeated, which no YAML reader accepts.
    #[test]
    fn each_yaml_result_is_its_own_document() {
        #[derive(serde::Serialize)]
        struct Row {
            attr: String,
        }
        let rows = [
            Row {
                attr: String::from("a"),
            },
            Row {
                attr: String::from("b"),
            },
        ];
        let stream: String = rows
            .iter()
            .map(|r| super::yaml_document(r).expect("serialize"))
            .collect();
        assert_eq!(stream, "---\nattr: a\n---\nattr: b\n");

        let docs: Vec<serde_norway::Value> = serde_norway::Deserializer::from_str(&stream)
            .map(|d| serde::Deserialize::deserialize(d).expect("document"))
            .collect();
        assert_eq!(docs.len(), 2, "the stream must parse as two documents");
    }

    /// The digest of the empty string, as published by `sha256sum`.
    const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn a_bare_hex_digest_parses() {
        let digest = super::parse_sha256_hex(EMPTY_SHA256).expect("parse");
        super::verify_sha256(b"", &digest, "test").expect("empty input must match");
    }

    #[test]
    fn a_sha256sum_line_parses() {
        let line = format!("{EMPTY_SHA256}  files.history\n");
        let digest = super::parse_sha256_hex(&line).expect("parse");
        super::verify_sha256(b"", &digest, "test").expect("empty input must match");
    }

    #[test]
    fn a_malformed_checksum_is_rejected() {
        for bad in ["", "not-hex", "abc", &"z".repeat(64)] {
            assert!(
                super::parse_sha256_hex(bad).is_err(),
                "{bad:?} must not parse as a digest"
            );
        }
    }

    /// A body that does not match its published digest must never be installed.
    #[test]
    fn a_body_that_does_not_match_its_digest_is_refused() {
        let digest = super::parse_sha256_hex(EMPTY_SHA256).expect("parse");
        let err = super::verify_sha256(b"tampered", &digest, "history")
            .expect_err("a mismatched body must be refused");
        assert!(
            err.to_string().contains("checksum mismatch"),
            "unexpected error: {err}"
        );
    }

    async fn spawn_sidecar_server(
        body: Vec<u8>,
        checksum: Vec<u8>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 1024];
                let n = match stream.read(&mut buf).await {
                    Ok(n) => n,
                    Err(_) => 0,
                };
                let slice = match buf.get(..n) {
                    Some(s) => s,
                    None => &[],
                };
                let req = String::from_utf8_lossy(slice);
                let payload = if req.starts_with("GET /sidecar.sha256 ") {
                    &checksum
                } else {
                    &body
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(payload).await;
                let _ = stream.shutdown().await;
            }
        });
        (format!("http://{addr}/sidecar"), handle)
    }

    #[tokio::test]
    async fn sidecar_download_and_finalize_round_trip() {
        use sha2::Digest;

        let payload = b"NXHShello-sidecar".to_vec();
        let digest = sha2::Sha256::digest(&payload);
        let mut hex = String::with_capacity(64);
        for b in digest {
            let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{b:02x}"));
        }
        let (url, server) =
            spawn_sidecar_server(payload.clone(), format!("{hex}\n").into_bytes()).await;

        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("files.history");
        super::download_sidecar_with_retry(&url, &dest, b"NXHS", 1024, "history")
            .await
            .expect("sidecar download succeeds");
        server.await.expect("server exits");

        let installed = std::fs::read(&dest).expect("read installed sidecar");
        assert_eq!(installed, payload);
    }

    #[tokio::test]
    async fn fetch_expected_digest_rejects_non_utf8_checksum() {
        let (url, server) = spawn_sidecar_server(b"NXHS".to_vec(), vec![0xff, 0xfe]).await;
        let client = reqwest::Client::new();
        let err = super::fetch_expected_digest(&client, &url, "history")
            .await
            .expect_err("non-utf8 checksum must fail");
        server.abort();
        assert!(
            err.to_string().contains("checksum is not text"),
            "unexpected error: {err}"
        );
        assert!(
            err.chain().nth(1).is_some(),
            "wrapped utf8 error should preserve its source"
        );
    }

    #[tokio::test]
    async fn finalize_sidecar_download_wraps_rename_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("does-not-exist.tmp");
        let dest = dir.path().join("files.history");
        let err = super::finalize_sidecar_download(&missing, &dest, "history")
            .await
            .expect_err("missing temp file must fail rename");
        assert!(
            err.to_string().contains("failed to rename history sidecar"),
            "unexpected error: {err}"
        );
        assert!(
            err.chain().nth(1).is_some(),
            "wrapped rename error should preserve io::Error source"
        );
    }

    #[test]
    fn find_command_providers_treats_corrupt_sidecar_as_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Write truncated/corrupt command index sidecars so CommandIndex::open
        // returns Error::Corrupt rather than Error::Missing.
        for name in [
            nixdex_core::command_index::FST_FILE,
            nixdex_core::command_index::POSTINGS_FILE,
            nixdex_core::command_index::PROVIDERS_FILE,
        ] {
            std::fs::write(dir.path().join(name), b"corrupt").expect("write corrupt sidecar");
        }
        let providers = super::find_command_providers("ls", dir.path())
            .expect("corrupt command sidecar should fall back to empty");
        assert!(providers.is_empty());
    }
}
