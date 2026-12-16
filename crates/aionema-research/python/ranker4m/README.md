# MemoryRanker4M workstation kit

This offline kit prepares and verifies data for [Aionema](../../../../README.md). It implements the four-stage workflow and v4 set-selection contract independently. The [published model](https://huggingface.co/Kohaku2580/Aionema-MemoryRanker4M) can be installed from the console without running any of the commands below.

## Prepare a dataset

Build the research CLI at the repository root. Start in an empty private work directory. All paths in this example are local. Replace the two asset paths with the matching frozen bundles.

```sh
cargo build --release --locked -p aionema-research --features ethos5m --bin aionema-ethos
EXE="$PWD/target/release/aionema-ethos"
WORK="$PWD/work"
mkdir -m 700 "$WORK"
cd "$WORK"
BUNDLE=/path/to/ethos
E5=/path/to/e5
"$EXE" source-4m generate 40 sources
"$EXE" source-4m audit sources
"$EXE" export-memory-set "$BUNDLE" "$E5" sources data
```

The example exercises shapes and provenance. It has no human labels for mention suitability. Its ordinary observations keep the identity signal masked. It cannot establish calibration quality.

For licensed training data, start with `source-4m catalog`. Select the relevant train files from its plan, supply the content and license digests, record the review decision, and run `source-4m prepare PLAN.json NEW_DIR`. The loader accepts local files only. Keep the approved originals, source revisions and permitted purposes with your research records.

Use `source-4m blind sources reviewer-a review-a.jsonl` and repeat for an independent reviewer. Each reviewer fills in the ballot. Mark unknown labels with JSON `null`. Label order is relevance, utility, mention suitability and personal preference. Resolve disagreements with a third reviewer, the arbitration role and a reason. Combine completed ballots into a separate file and run `source-4m review sources votes.jsonl reviewed`. Audit and export the reviewed directory. The exporter omits sealed groups and writes an evidence index, checksums and buckets of width 8, 16, 32 or 64. Keep the index with the shards.

## Inspect or train on the workstation

Use Python 3.11 or 3.12. Run the following in the directory containing the `ranker4m` package. Choose the appropriate PyTorch build for the device. Run the audit before launching any training.

```sh
python -m pip install -r ranker4m/requirements.txt
python -m ranker4m audit --authorized-local --data /path/to/data
python -m unittest ranker4m.tests
```

The audit checks hashes, masks, group boundaries, evidence links and label coverage. Review the counts in each partition. Set aside human annotation and arbitration time for missing or inconsistent labels.

Start a run only on your training machine, using a fresh output directory.

```sh
python -m ranker4m train --authorized-local --data /path/to/data --output /path/to/run --device cuda:0
```

Stage A learns per-candidate evidence scores, B learns set selection and stopping, C learns the bounded personal head and D calibrates the outputs. Use `--bf16` for mixed precision in A and B on supported CUDA devices. To resume, add `--resume /path/to/run/latest.pt`, keep the same data and settings, and choose a new output directory. Keep optimizer checkpoints private.

## Verify the handoff

The active ZIP includes FP32 SafeTensors and ONNX, model and feature contracts, calibration, training metadata, synthetic reference vectors and a manifest. Check its reported SHA-256 through the research CLI before installation.

```sh
"$EXE" verify-ranker4m "$BUNDLE" "$E5" ACTIVE.zip SHA256
"$EXE" inspect-observation4m "$BUNDLE" "$E5" OBSERVATION.zip SHA256
```

The second command is for offline-only packages from an incomplete calibration. The active loader rejects those packages. They are separate from the console’s Observe mode, which previews the decisions of a fully verified model. The program never promotes a validation result to a live setting.
