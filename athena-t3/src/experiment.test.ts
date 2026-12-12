import { describe, expect, it } from "vite-plus/test";
import { coordinates, parseExperiment } from "./experiment";
import type { Origin } from "./contract";

describe("Research measurements", () => {
  it("preserves raw columns, text, invalid values, empty cells and broken lines", () => {
    const p = parseExperiment(
      "table.csv",
      "time,score,name\n0,10,first\n1,,second\n2,30,third\n3,oops,fourth\n4,50,last\n",
    );
    expect(p.keys).toEqual(["time", "score", "name"]);
    expect(p.rows[1]).toEqual(["1", "", "second"]);
    expect(p.series[1]).toMatchObject({ values: [10, null, 30, null, 50], missing: 1, invalid: 1 });
    expect(coordinates(p, 1, 0).runs).toEqual([[0], [2], [4]]);
    expect(parseExperiment("empty.tsv", "a\tb\n\t\n").rows).toEqual([["", ""]]);
  });
  it("uses the actual time scale and separates different units", () => {
    const p = parseExperiment("irregular.csv", "t,score\n0,10\n1,12\n1000,15");
    const points = coordinates(p, 1, 0);
    expect(points.x[1]! - points.x[0]!).toBeCloseTo((points.x[2]! - points.x[0]!) / 1000, 8);
    expect(coordinates(p, 1, -1).x[1]).toBe(260);
    const rc = parseExperiment("rc.json", '{"targetHz":100,"capacitanceF":1e-6,"verified":true}');
    expect(rc.series.map((s) => s.values)).toEqual([[100], [1e-6]]);
  });
  it("uses a positive logarithmic frequency axis only when requested, keeping raw time and voltage", () => {
    const p = parseExperiment(
      "rc_sweep.csv",
      "frequency_hz,gain_v_per_v,phase_deg\n1,1,0\n10,0.9,-45\n100,0.25,-85",
    );
    expect(coordinates(p, 1, 0, true).x).toEqual([80, 260, 440]);
    expect(coordinates(p, 1, 0).x[1]).toBeLessThan(150);
    const step = parseExperiment(
      "rc_simulation.json",
      JSON.stringify({
        transient_samples: [
          { time_s: 0, v_out_v: 0 },
          { time_s: 0.001, v_out_v: 0.63 },
        ],
      }),
    );
    expect(step.keys).toEqual(["time_s", "v_out_v"]);
    expect(coordinates(step, 1, 0, true)).toEqual(coordinates(step, 1, 0, false));
  });
  it("never treats supplied verdicts as independent replay", () => {
    const p = parseExperiment(
      "manual.json",
      JSON.stringify({
        baseline_balanced_accuracy: 0.8,
        proposed_balanced_accuracy: 0.6,
        supported: true,
        reproduced: true,
        minimum_improvement: 0.1,
      }),
    );
    expect(p.verification).toMatchObject({ meets: false, conflict: true });
    expect(p.verification?.replay).toBeUndefined();
    expect(p.verification?.supported).toBeUndefined();
  });
  it("requires a matching host trial even when the filename is identical", () => {
    const raw = JSON.stringify({
      baseline_balanced_accuracy: 0.5,
      proposed_balanced_accuracy: 0.625,
      improvement: 0.125,
      supported: true,
      reproduced: true,
      minimum_improvement: 0.1,
    });
    const receipt = {
      name: "trial-1-verification_report.json",
      sha256: "a".repeat(64),
      size: raw.length,
      media_type: "application/json",
      version: 1,
    };
    const origin: Origin = {
      thread: "one",
      receipt,
      trial: {
        receipt,
        seed: 42,
        baseline: 0.5,
        proposed: 0.625,
        minimum: 0.1,
        improvement: 0.125,
        reproduced: true,
        supported: true,
      },
    };
    expect(parseExperiment(receipt.name, raw).verification?.replay).toBeUndefined();
    expect(parseExperiment(receipt.name, raw, origin).verification?.replay).toBe(true);
    expect(() => parseExperiment(receipt.name, raw.replace("0.625", "0.875"), origin)).toThrow();
  });
});
