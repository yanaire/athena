// Synthetic preview only. No workspace, provider, session, or execution is connected.
pub(super) const INDEX: &str = r#"{
  "contractVersion": 1,
  "outputs": [
    {
      "project": "athena-preview",
      "name": "manuscript-draft.md",
      "version": 1,
      "media_type": "text/markdown",
      "session": null,
      "run": null,
      "sha256": "dad9727e47ea06fea48ed9b7b1cb0853bd956aac7030762f05ee4a752a77f2af",
      "size": 750
    },
    {
      "project": "athena-preview",
      "name": "rc_response.csv",
      "version": 1,
      "media_type": "text/csv",
      "session": null,
      "run": null,
      "sha256": "2e2edc44a04274a9b791ad2dd8391663eb1e995d5fc1a0fa215e631b3bbc8910",
      "size": 152
    },
    {
      "project": "athena-preview",
      "name": "AthenaModel.step",
      "version": 1,
      "media_type": "model/step",
      "session": null,
      "run": null,
      "sha256": "22f43cb7200fbcf492f9350e29ac8a99ac9781ac073ed389643ccd13f26c306f",
      "size": 15340
    }
  ]
}"#;

pub(super) const REPORT: &str = r#"# Where does a 1 kHz low-pass filter start to roll off?

Draft · Synthetic example

At 1 kHz, the output voltage falls to 70.7% of its low-frequency value.
That is a gain of −3.01 dB, or half the power for an unchanged load.

## How the curve was calculated

For an ideal first-order RC filter with a 1 kHz cutoff, the voltage gain
is 1 / √(1 + (f / 1000)²), where f is in hertz. The CSV gives the gain
in decibels at nine frequencies from 10 Hz to 10 kHz.

## What to look for

At 500 Hz the loss is only 0.97 dB. At 2 kHz it reaches 6.99 dB.
By 10 kHz the output is about one tenth of the input (−20.04 dB).

These values are calculated, not measured. The separate STEP file is a
sample plate for the viewer and is not part of the circuit.
"#;

pub(super) const CSV: &str = r#"frequency_hz,gain_db
10,-0.000434
50,-0.010844
100,-0.043214
200,-0.170333
500,-0.969100
1000,-3.010300
2000,-6.989700
5000,-14.149733
10000,-20.043214
"#;

pub(super) const STEP: &str = include_str!("AthenaModel.step");
