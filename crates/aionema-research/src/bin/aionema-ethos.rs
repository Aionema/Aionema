//! Local shadow inference for a pinned, frozen Ethos-5M model.
#[path = "aionema-ethos/bucket.rs"]
mod bucket;
#[path = "aionema-ethos/set_package.rs"]
mod set_package;
#[path = "aionema-ethos/source.rs"]
mod source;
#[path = "aionema-ethos/text.rs"]
mod text;

use aionema_life::ethos::{MAX_CANDIDATES, PARAMETER_COUNT, PARAMETERS, assets};
use aionema_runtime::ethos::{Checkpoint, Request, replay};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::error::Error;
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const CHECKPOINT_LIMIT: u64 = 128 * 1024 * 1024;
const HELP: &str = "aionema-ethos describe\naionema-ethos export-memory-set BUNDLE E5_DIR SOURCE NEW_DIRECTORY\naionema-ethos source-4m catalog|generate|prepare|audit|blind|review ...\naionema-ethos check-gpu BACKEND BUNDLE E5_DIR\naionema-ethos identity-status LIFE_DB BUNDLE E5_DIR\naionema-ethos verify-ranker4m BUNDLE E5_DIR HANDOFF.zip SHA256 [--install NEW_DIR]\naionema-ethos inspect-observation4m BUNDLE E5_DIR HANDOFF.zip SHA256\naionema-ethos example\naionema-ethos inspect BUNDLE\naionema-ethos verify-vectors BUNDLE\naionema-ethos verify-text-assets BUNDLE [E5_DIR]\naionema-ethos verify-text BUNDLE E5_DIR\naionema-ethos example-text\naionema-ethos replay-text BUNDLE E5_DIR REQUEST.json [--include-features]\naionema-ethos project BUNDLE INPUT.json\naionema-ethos replay BUNDLE REQUEST.json [--resume CHECKPOINT.json] [--save NEW_CHECKPOINT.json]";

fn read<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > limit {
        return Err("input must be a regular file within the size limit".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err("input exceeds the size limit".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}
fn save(path: &Path, checkpoint: &Checkpoint) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        serde_json::to_writer(&mut writer, checkpoint)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    if temporary.as_file().metadata()?.len() > CHECKPOINT_LIMIT {
        return Err("checkpoint exceeds the supported size limit".into());
    }
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Memories {
    vectors: Vec<Vec<f32>>,
}

fn example() -> Value {
    // The sample has no text embedding or retrieved memory. Both valid actions are local intentions.
    let mut x = vec![0.0_f32; 512];
    x[384] = 1.;
    x[384 + 13] = 1.;
    for slot in [0, 8, 13, 14, 24, 25] {
        x[416 + slot] = 1.;
    }
    let candidates = [0_u8, 1_u8].map(|id| {
        let mut features = vec![0.0_f32; 416];
        features[384 + usize::from(id)] = 1.;
        json!({"features":features,"type_id":id,"valid":true})
    });
    json!({"life":"00000000-0000-4000-8000-000000000001",
        "scope":{"platform":"replay","account":"local","audience":"group","conversation":"Observatory","topic":null},
        "branch":"synthetic-observation","events":[{"sequence":1,"id":"observation-1","mode":"active",
        "dt_seconds":0.0,"caps":[0.03,0.0,1.0],"x":x,"candidates":candidates}]})
}
fn run(args: &[OsString]) -> Result<Value> {
    let Some((command, args)) = args.split_first() else {
        return Err(HELP.into());
    };
    match (command.to_str(), args) {
        (Some("source-4m"), _) => source::run(args),
        (Some("export-memory-set"), [core, e5, source, output]) => bucket::run(
            Path::new(core),
            Path::new(e5),
            Path::new(source),
            Path::new(output),
        ),
        (Some("check-gpu"), [backend, core, e5]) => {
            use aionema_life::compute;
            let backend: compute::GpuBackend =
                serde_json::from_value(json!(backend.to_str().ok_or(HELP)?))?;
            let (api, name) = compute::probe_for(backend).map_err(|e| e.code())?;
            let bundle = aionema_life::ethos::e5::Bundle::open(Path::new(core), Path::new(e5))?;
            let text = "The telescope has a new blue lens. 观测台的新镜片是蓝色的。";
            let reference = bundle.encoder.encode(text)?;
            let (out, report) = compute::with_backend(true, api, || bundle.encoder.encode(text));
            let out = out?;
            let error = out
                .embedding
                .iter()
                .zip(&reference.embedding)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0_f32, f32::max);
            if out.input_ids != reference.input_ids
                || out.embedding.len() != 384
                || out.embedding.iter().any(|v| !v.is_finite())
                || error > 1e-4
                || report.gpu_ops == 0
                || report.fallback.is_some()
            {
                return Err("GPU failed the local E5 consistency check".into());
            }
            Ok(
                json!({"backend":api,"device":name,"gpu_ops":report.gpu_ops,"dimensions":out.embedding.len(),"max_absolute_error":error}),
            )
        }
        (Some("identity-status"), [db, core, e5]) => {
            let ledger = aionema_runtime::store::Ledger::open_read_only(Path::new(db))?;
            let state = ledger.snapshot()?;
            let grant = state
                .grants()
                .iter()
                .find(|g| g.can_send)
                .or_else(|| state.grants().first())
                .ok_or("no native source")?;
            let model = aionema_life::ethos::e5::Bundle::open(Path::new(core), Path::new(e5))?;
            Ok(serde_json::to_value(
                ledger.identity_signals(&model, &grant.scope)?,
            )?)
        }
        (Some("inspect-observation4m"), [core, e5, archive, hash]) => {
            use aionema_runtime::ethos::memory_ranking::{Verified, read_package};
            let bundle = aionema_life::ethos::e5::Bundle::open(Path::new(core), Path::new(e5))?;
            let report = Verified::inspect_observation(
                &read_package(Path::new(archive))?,
                hash.to_str().ok_or(HELP)?,
                &bundle,
            )?;
            Ok(json!({"verified":true,"observation_only":true,"installable":false,"report":report}))
        }
        (Some("verify-ranker4m"), [core, e5, archive, hash, extra @ ..]) => {
            let install = match extra {
                [] => None,
                [flag, target] if flag == "--install" => Some(Path::new(target)),
                _ => return Err(HELP.into()),
            };
            set_package::verify(
                Path::new(core),
                Path::new(e5),
                Path::new(archive),
                hash.to_str().ok_or(HELP)?,
                install,
            )
        }
        (Some("example"), []) => Ok(example()),
        (Some("describe"), []) => Ok(json!({"architecture":"GRU-multiscale-delta-plasticity",
            "parameters":PARAMETERS.iter().map(|p|json!({"name":p.name,"shape":p.shape})).collect::<Vec<_>>(),
            "parameter_count":PARAMETER_COUNT,"input_width":512,"candidate_width":416,"candidate_limit":MAX_CANDIDATES,
            "state_shapes":{"f":[384],"a":[128],"p":[320],"i":[192],"P":[128,128]},"state_bytes_fp32":69632})),
        (Some("inspect"), [bundle]) => {
            let core = assets::load_preencoded(Path::new(bundle))?;
            Ok(
                json!({"backend":"rust-fp32","input":"preencoded","model":core.descriptor(),"operators":core.model().config()}),
            )
        }
        (Some("verify-vectors"), [bundle]) => Ok(serde_json::to_value(assets::verify_vectors(
            Path::new(bundle),
        )?)?),
        (Some("example-text"), []) => Ok(text::example()),
        (Some("verify-text-assets"), [bundle, e5]) => text::inspect(bundle, e5),
        (Some("verify-text"), [bundle, e5]) => text::verify(bundle, e5),
        (Some("replay-text"), [bundle, e5, input]) => text::run(bundle, e5, input, false),
        (Some("replay-text"), [bundle, e5, input, flag]) if flag == "--include-features" => {
            text::run(bundle, e5, input, true)
        }
        (Some("verify-text-assets"), [bundle]) => {
            let data = assets::verify_text_assets(Path::new(bundle))?;
            Ok(
                json!({"model":data.descriptor,"encoder_revision":data.encoder_revision,"projection_sha256":data.memory_projection.sha256}),
            )
        }
        (Some("project"), [bundle, input]) => {
            let projection = assets::load_projection(Path::new(bundle))?;
            let memories: Memories = read(Path::new(input), 256 * 1024)?;
            Ok(
                json!({"projection_sha256":projection.sha256,"memory":projection.project(&memories.vectors)?}),
            )
        }
        (Some("replay"), [bundle, input, options @ ..]) => {
            let mut resume = None;
            let mut output: Option<PathBuf> = None;
            let mut flags = options.chunks_exact(2);
            for flag in &mut flags {
                match flag[0].to_str() {
                    Some("--resume") if resume.is_none() => resume = Some(PathBuf::from(&flag[1])),
                    Some("--save") if output.is_none() => output = Some(PathBuf::from(&flag[1])),
                    _ => return Err(HELP.into()),
                }
            }
            if !flags.remainder().is_empty() {
                return Err(HELP.into());
            }
            let request: Request = read(Path::new(input), 128 * 1024 * 1024)?;
            let previous = resume
                .as_deref()
                .map(|p| read(p, CHECKPOINT_LIMIT))
                .transpose()?;
            let core = assets::load_preencoded(Path::new(bundle))?;
            let result = replay(&core, request, previous)?;
            if let Some(target) = output {
                save(&target, &result.checkpoint)?;
            }
            Ok(serde_json::to_value(result)?)
        }
        _ => Err(HELP.into()),
    }
}
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() || args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{HELP}");
        return;
    }
    let result = run(&args).and_then(|value| {
        let mut out = BufWriter::new(std::io::stdout().lock());
        serde_json::to_writer(&mut out, &value)?;
        out.write_all(b"\n")?;
        out.flush()?;
        Ok(())
    });
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
