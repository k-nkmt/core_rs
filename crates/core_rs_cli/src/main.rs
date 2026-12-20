use clap::{Args, Parser, Subcommand};
use core_rs_cli::{
    DEFAULT_UPDATE_REPO, ExternalDictionaryPaths, RuleFormat, SelfUpdateOptions,
    UpdateCacheOptions, ValidateOptions, execute_validate, run_self_update, update_cache,
};
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "core-rs", version, about = "Offline CDISC rule validation")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Validate a dataset submission and write a JSON report.
    Validate(ValidateArgs),
    /// Download and validate CDISC Library resources into the local cache.
    UpdateCache(UpdateCacheArgs),
    /// Check for or apply a newer release binary from GitHub Releases.
    SelfUpdate(SelfUpdateArgs),
}

#[derive(Args)]
struct SelfUpdateArgs {
    /// Check for updates without replacing the binary.
    #[arg(long)]
    check: bool,
    /// Install or check a specific release version (e.g. 0.2.0 or v0.2.0).
    #[arg(long)]
    version: Option<String>,
    /// Apply the update without interactive confirmation.
    #[arg(short = 'y', long)]
    yes: bool,
    /// GitHub repository in owner/name form.
    #[arg(long, env = "CORE_RS_UPDATE_REPO", default_value = DEFAULT_UPDATE_REPO)]
    repo: String,
    /// Optional GitHub token for authenticated release API access.
    #[arg(long, env = "GITHUB_TOKEN", hide_env_values = true)]
    token: Option<String>,
}

#[derive(Args)]
struct UpdateCacheArgs {
    #[arg(short = 'c', long = "cache-path", visible_alias = "cache")]
    cache_path: PathBuf,
    #[arg(long, env = "CDISC_LIBRARY_API_KEY", hide_env_values = true)]
    apikey: Option<String>,
    #[arg(short = 's', long)]
    standard: Option<String>,
    #[arg(short = 'v', long)]
    version: Option<String>,
    #[arg(long)]
    substandard: Option<String>,
    #[arg(long = "additional-ig")]
    additional_ig: Vec<String>,
    #[arg(long = "controlled-terminology-package")]
    controlled_terminology_package: Vec<String>,
    #[arg(long = "no-ct-catalog")]
    no_ct_catalog: bool,
    #[arg(long = "rules-url")]
    rules_url: Option<String>,
    #[arg(long = "rules-dir")]
    rules_dir: Option<PathBuf>,
    #[arg(long = "reference-table")]
    reference_table: Vec<String>,
    #[arg(long = "api-base-url", default_value = "https://library.cdisc.org/api")]
    api_base_url: String,
}

#[derive(Args)]
#[command(
    after_help = "Legacy short aliases accepted by this subcommand: -ss (--substandard), -ft (--filetype), -dp (--dataset-path), -dxp (--define-xml-path), -er (--exclude-rules), -lr (--local-rules), -ct (--controlled-terminology-package), -ca (--cache), -of (--output-format)"
)]
struct ValidateArgs {
    #[arg(short = 's', long)]
    standard: Option<String>,
    #[arg(short = 'v', long)]
    version: Option<String>,
    #[arg(long)]
    substandard: Option<String>,
    #[arg(short = 'd', long)]
    data: Option<PathBuf>,
    #[arg(long)]
    filetype: Vec<String>,
    #[arg(long)]
    dataset_path: Vec<PathBuf>,
    #[arg(long)]
    define_xml_path: Option<PathBuf>,
    #[arg(long)]
    stf_path: Option<PathBuf>,
    #[arg(long = "extra-table")]
    extra_table: Vec<String>,
    #[arg(short = 'r', long = "rules", visible_alias = "rule")]
    rules: Vec<String>,
    #[arg(long = "exclude-rules", visible_alias = "exclude-rule")]
    exclude_rules: Vec<String>,
    #[arg(long = "local-rules")]
    local_rules: Vec<PathBuf>,
    #[arg(long = "rule-format", default_value = "cdisc")]
    rule_format: String,
    #[arg(long = "controlled-terminology-package")]
    controlled_terminology_package: Vec<String>,
    #[arg(long)]
    whodrug: Option<PathBuf>,
    #[arg(long)]
    meddra: Option<PathBuf>,
    #[arg(long)]
    loinc: Option<PathBuf>,
    #[arg(long)]
    loinc_version: Option<String>,
    #[arg(long)]
    medrt: Option<PathBuf>,
    #[arg(long)]
    unii: Option<PathBuf>,
    #[arg(long)]
    snomed: Option<PathBuf>,
    #[arg(long = "cache", visible_alias = "cache-path")]
    cache: Option<PathBuf>,
    #[arg(short = 'o', long)]
    output: Option<PathBuf>,
    #[arg(long = "output-format", value_delimiter = ',', num_args = 1..)]
    output_format: Vec<String>,
    #[arg(long = "empty-to-null", default_value_t = true, action = clap::ArgAction::Set)]
    empty_to_null: bool,
    /// Exclude dataset files that fail to load instead of failing validation.
    #[arg(long)]
    skip_invalid_datasets: bool,
}

fn legacy_long_option(argument: &str) -> Option<&'static str> {
    match argument {
        "-ss" => Some("--substandard"),
        "-ft" => Some("--filetype"),
        "-dp" => Some("--dataset-path"),
        "-dxp" => Some("--define-xml-path"),
        "-er" => Some("--exclude-rules"),
        "-lr" => Some("--local-rules"),
        "-ct" => Some("--controlled-terminology-package"),
        "-ca" => Some("--cache"),
        "-of" => Some("--output-format"),
        _ => None,
    }
}

fn normalize_legacy_args(arguments: Vec<OsString>) -> Vec<OsString> {
    arguments
        .into_iter()
        .map(|argument| {
            argument
                .to_str()
                .and_then(legacy_long_option)
                .map_or(argument.clone(), OsString::from)
        })
        .collect()
}

fn parse_extra_table(raw: &str) -> Result<(String, PathBuf), String> {
    let Some((name, path)) = raw.split_once('=') else {
        return Err(format!("--extra-table must use NAME=PATH, got {raw:?}"));
    };
    if name.trim().is_empty() || path.trim().is_empty() {
        return Err(format!(
            "--extra-table must use a non-empty NAME=PATH, got {raw:?}"
        ));
    }
    Ok((name.to_string(), PathBuf::from(path)))
}

fn parse_additional_ig(raw: &str) -> Result<(String, String), String> {
    let Some((standard, version)) = raw.split_once(':') else {
        return Err(format!(
            "--additional-ig must use STANDARD:VERSION, got {raw:?}"
        ));
    };
    if standard.trim().is_empty() || version.trim().is_empty() {
        return Err(format!(
            "--additional-ig must use a non-empty STANDARD:VERSION, got {raw:?}"
        ));
    }
    Ok((standard.to_string(), version.to_string()))
}

fn parse_reference_table(raw: &str) -> Result<(String, String), String> {
    let Some((name, location)) = raw.split_once('=') else {
        return Err(format!(
            "--reference-table must use NAME=PATH_OR_URL, got {raw:?}"
        ));
    };
    if name.trim().is_empty() || location.trim().is_empty() {
        return Err(format!(
            "--reference-table must use a non-empty NAME=PATH_OR_URL, got {raw:?}"
        ));
    }
    Ok((name.to_string(), location.to_string()))
}

fn update_options_from_args(args: UpdateCacheArgs) -> Result<UpdateCacheOptions, String> {
    let additional_igs = args
        .additional_ig
        .iter()
        .map(|raw| parse_additional_ig(raw))
        .collect::<Result<Vec<_>, _>>()?;
    let reference_tables = args
        .reference_table
        .iter()
        .map(|raw| parse_reference_table(raw))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(UpdateCacheOptions {
        cache_path: args.cache_path,
        api_key: args.apikey,
        api_base_url: args.api_base_url,
        standard: args.standard,
        version: args.version,
        substandard: args.substandard,
        additional_igs,
        ct_packages: args.controlled_terminology_package,
        fetch_ct_catalog: !args.no_ct_catalog,
        rules_url: args.rules_url,
        rules_dir: args.rules_dir,
        reference_tables,
    })
}

fn options_from_args(args: ValidateArgs) -> Result<ValidateOptions, String> {
    let rule_format = match args.rule_format.to_ascii_lowercase().as_str() {
        "cdisc" => RuleFormat::Cdisc,
        "custom" => RuleFormat::Custom,
        other => return Err(format!("unsupported --rule-format {other:?}")),
    };
    let extra_tables = args
        .extra_table
        .iter()
        .map(|raw| parse_extra_table(raw))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ValidateOptions {
        standard: args.standard,
        version: args.version,
        substandard: args.substandard,
        data: args.data,
        filetypes: args.filetype,
        dataset_paths: args.dataset_path,
        define_xml_path: args.define_xml_path,
        stf_path: args.stf_path,
        extra_tables,
        rules: args.rules,
        exclude_rules: args.exclude_rules,
        local_rules: args.local_rules,
        rule_format,
        controlled_terminology_packages: args.controlled_terminology_package,
        ct_environment: std::env::var("CT").ok(),
        dictionaries: ExternalDictionaryPaths {
            whodrug: args.whodrug,
            meddra: args.meddra,
            loinc: args.loinc,
            loinc_version: args.loinc_version,
            medrt: args.medrt,
            unii: args.unii,
            snomed: args.snomed,
        },
        cache: args.cache,
        output: args.output,
        output_formats: args.output_format,
        empty_to_null: args.empty_to_null,
        skip_invalid_datasets: args.skip_invalid_datasets,
        ..ValidateOptions::default()
    })
}

fn main() {
    let cli = Cli::parse_from(normalize_legacy_args(std::env::args_os().collect()));
    let code = match cli.command {
        Commands::Validate(args) => match options_from_args(args)
            .and_then(|options| execute_validate(&options).map_err(|error| error.to_string()))
        {
            Ok(execution) => {
                println!("{}", execution.envelope_json);
                0
            }
            Err(error) => {
                eprintln!("core-rs validate: {error}");
                2
            }
        },
        Commands::UpdateCache(args) => match update_options_from_args(args)
            .and_then(|options| update_cache(&options).map_err(|error| error.to_string()))
        {
            Ok(summary) => {
                println!("{}", serde_json::to_string(&summary).unwrap());
                0
            }
            Err(error) => {
                eprintln!("core-rs update-cache: {error}");
                2
            }
        },
        Commands::SelfUpdate(args) => self_update_command(args),
    };
    std::process::exit(code);
}

fn self_update_command(args: SelfUpdateArgs) -> i32 {
    let options = |check_only: bool| SelfUpdateOptions {
        repo: args.repo.clone(),
        target_version: args.version.clone(),
        check_only,
        auth_token: args.token.clone(),
        target: None,
    };
    if args.check {
        return match run_self_update(&options(true)) {
            Ok(summary) => {
                println!("{}", serde_json::to_string(&summary).unwrap());
                0
            }
            Err(error) => {
                eprintln!("core-rs self-update: {error}");
                2
            }
        };
    }
    if !args.yes {
        // Confirm on stderr before replacing: probe first, exit
        // quietly when already current, and never write the binary
        // without an affirmative answer.
        let probe = match run_self_update(&options(true)) {
            Ok(summary) => summary,
            Err(error) => {
                eprintln!("core-rs self-update: {error}");
                return 2;
            }
        };
        if probe.status != "update_available" {
            println!("{}", serde_json::to_string(&probe).unwrap());
            return 0;
        }
        eprint!(
            "Update core-rs v{} -> v{} from {}? [y/N]: ",
            probe.current_version, probe.target_version, probe.repository
        );
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err() {
            answer.clear();
        }
        let answer = answer.trim().to_ascii_lowercase();
        if answer != "y" && answer != "yes" {
            eprintln!("core-rs self-update: aborted; binary unchanged");
            return 1;
        }
    }
    match run_self_update(&options(false)) {
        Ok(summary) => {
            println!("{}", serde_json::to_string(&summary).unwrap());
            0
        }
        Err(error) => {
            eprintln!("core-rs self-update: {error}");
            2
        }
    }
}
