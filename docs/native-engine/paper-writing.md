# Native paper writing stages

Athena can run a local writing workflow over a completed numeric reproduction and exact source editions. Assign three distinct project bots. Use an overall or mission bot for planning and evidence indexing, a worker for drafting and revision, and a reviewer for the independent critique.

```sh
athena-native --endpoint http://127.0.0.1:11434 paper write \
  --db ./native-data/study.db --project PROJECT --plan-version VERSION \
  --title "Reproducibility of the sample mean" --model LOCAL_MODEL \
  --planner PLANNER --writer WRITER --reviewer REVIEWER \
  --source-edition discovery-crossref.json@1 \
  --source-edition discovery-arxiv.json@1
```

The workflow re-assesses the exact trial version before asking a model to write. It freezes the matching worker and reviewer measurements, hypothesis outcome, bot profile revisions, and source version digests. Saved discovery editions provide bibliographic metadata. An explicitly selected plain-text edition contributes a labeled excerpt with its byte range. The index records omitted entries when a bounded selection is needed.

Five separate local model runs produce an outline, literature and evidence index, draft, refined draft, and reviewer response. Each uses an isolated session with tools disabled. A stage sees the frozen evidence and the exact parent artifacts specified in its input. The review receives the exact refined draft, the frozen evidence, and the reviewer role. The receipt identifies each run, bot revision, and parent artifact.

The evidence edition contains factual values from the original tool receipts and fields from the pinned literature editions. Model drafts remain unverified. Unknown numeric evidence labels, a missing measurement citation, an explicit reviewer rejection, or incomplete review coverage produce a rejection. Passing those checks yields `human_review_required`. A stopped model or failed stage yields `incomplete` and retains completed stage outputs. Another invocation creates a new writing receipt.

Export an exact edition with `athena-native research export --edition NAME@VERSION`. The existing `research manuscript` command renders the separate reproducibility report and can compile its TeX.

The staged design follows PaperOrchestra's division of outlining, literature synthesis, writing and refinement. Native Athena adds typed evidence receipts and a distinct reviewer run. [PaperOrchestra publication](https://research.google/pubs/paperorchestra-a-multi-agent-framework-for-automated-ai-research-paper-writing/)

The live arm64 Ollama run used `qwen3:0.6b` and the isolated reproduction of the synthetic samples `[2, 3, 10]`. All five writing stages completed. The reviewer returned an explicit rejection. The evidence edition retains the measured mean of 5.0 and four bibliographic entries from the pinned Crossref and arXiv editions. The stage and artifact digests were checked against the reopened database. [Live receipt](evidence/synthetic-writing.json)

The opt-in `--revise-on-rejection` flag admits one additional editorial revision and one fresh reviewer session under the original deadline. The editor receives the exact rejected prose and reviewer response. The new reviewer receives the revised text and the frozen evidence. The receipt retains both decisions and the SHA-256 of each draft. A separate real Ollama run completed all seven stages. The first review failed the structured verdict check. The second reviewer explicitly rejected the revision. Neither version has verified claims. [Revision receipts](evidence/synthetic-writing-revision.json)

## Verify a saved citation

`athena-native paper verify-citation --db <db> --project <project> --source-edition discovery-crossref.json@1 --doi <doi>` reopens the selected edition and sends its DOI to Crossref. Athena compares title, publication year and ordered author names, and retains the dated authority record and any reference DOIs the registry reported. A missing author or year yields a partial match. Registry lookup failures and a missing Crossref record have distinct outcomes. A separate export of the versioned report verifies its digest. The comparison covers bibliographic identity. Establishing evidentiary support for a manuscript claim still requires checking the text of the cited work.

The live check for `10.7490/f1000research.1113332.1` matched all three fields. [Execution receipt](evidence/crossref-citation.json) · [Crossref REST API](https://www.crossref.org/documentation/retrieve-metadata/rest-api/)

## A plotting worker for numeric experiments

Pass `--plotter BOT_ID` to `paper write` to give a fourth, separately registered worker the outline and frozen study facts. It chooses an input-order or ascending-rank plot. The host validates the choice and calculates every coordinate from the original observations. It publishes an SVG identifying the plotting task and includes that exact edition in every subsequent writing stage. A model-supplied value, unexpected instruction, or malformed specification stops the workflow before drafting.

In a local six-stage Qwen run the plotting worker selected input order. The three plotted values were 2, 3 and 10. The final reviewer rejected the prose. [Published figure](evidence/synthetic-writing-figure.svg) · [Run, author and edition receipts](evidence/synthetic-writing-figure.json)
