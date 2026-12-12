import { parseDelimitedPreview } from "@t3tools/shared/delimitedPreview";
import { validTrial, type Origin } from "./contract";

export type Verification = {
  baseline: number;
  proposed: number;
  minimum?: number;
  meets?: boolean;
  conflict: boolean;
  replay?: boolean;
  supported?: boolean;
};
type Series = {
  column: number;
  label: string;
  values: (number | null)[];
  missing: number;
  invalid: number;
};
export interface Plot {
  keys: string[];
  rows: string[][];
  series: Series[];
  axis: number;
  verification?: Verification;
  accuracy?: number;
}
const isRecord = (x: unknown): x is Record<string, unknown> =>
  !!x && typeof x === "object" && !Array.isArray(x);
const isNumber = (x: unknown): x is number => typeof x === "number" && Number.isFinite(x);
const probability = (x: unknown): x is number => isNumber(x) && x >= 0 && x <= 1;
const scalar = (x: string) =>
  /^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/.test(x.trim()) && Number.isFinite(Number(x))
    ? Number(x)
    : null;
const blank = (s: string) => /^(?:n\/?a|nan|null)?$/i.test(s.trim());
const MAX_ROWS = 20_000;
function invalid(): never {
  throw new Error("Unsupported measurements");
}
function table(keys: string[], raw: unknown[][]): Plot {
  if (
    !raw.length ||
    raw.length > MAX_ROWS ||
    !keys.length ||
    keys.length > 64 ||
    keys.some((k) => !k.trim() || k.length > 200) ||
    new Set(keys).size !== keys.length ||
    raw.some((r) => r.length > keys.length)
  )
    return invalid();
  const rows = raw.map((row) =>
    keys.map((_, i) => {
      const v = row[i];
      return v == null ? "" : typeof v === "object" ? JSON.stringify(v) : String(v);
    }),
  );
  const series: Series[] = [];
  for (const [column, label] of keys.entries()) {
    let missing = 0,
      invalid = 0;
    const values = rows.map((row) => {
      const token = row[column]!;
      if (blank(token)) {
        missing++;
        return null;
      }
      const value = scalar(token);
      if (value === null) invalid++;
      return value;
    });
    if (missing + invalid < rows.length) series.push({ column, label, values, missing, invalid });
  }
  // A time column or a leading label is a candidate X axis. All columns,
  // including empty/text-only ones, remain available in the table.
  const axis = keys.length > 1 && (series[0]?.column !== 0 || series.length > 1) ? 0 : -1;
  return { keys, rows, series, axis };
}

function comparison(data: Record<string, unknown>, origin?: Origin): Plot {
  const a = data.baseline_balanced_accuracy,
    b = data.proposed_balanced_accuracy;
  if (!probability(a) || !probability(b)) return invalid();
  const minimum = probability(data.minimum_improvement) ? data.minimum_improvement : undefined;
  const gain = b - a;
  const meets = minimum !== undefined ? gain + Number.EPSILON >= minimum : undefined;
  const proof = origin?.trial;
  if (
    proof &&
    (!validTrial(proof, origin.receipt) ||
      proof.baseline !== a ||
      proof.proposed !== b ||
      proof.minimum !== minimum ||
      proof.reproduced !== data.reproduced ||
      proof.supported !== data.supported ||
      proof.improvement !== data.improvement)
  )
    return invalid();
  const conflict =
    (typeof data.supported === "boolean" &&
      meets !== undefined &&
      ((data.supported && !meets) || (data.reproduced === true && !data.supported && meets))) ||
    (data.improvement !== undefined &&
      (!isNumber(data.improvement) || Math.abs(data.improvement - gain) > 1e-9)) ||
    (data.minimum_improvement !== undefined && minimum === undefined);
  return {
    ...table(
      ["Method", "balanced_accuracy"],
      [
        ["Baseline", a],
        ["Proposed", b],
      ],
    ),
    verification: {
      baseline: a,
      proposed: b,
      conflict,
      ...(minimum !== undefined && meets !== undefined ? { minimum, meets } : {}),
      ...(proof ? { replay: proof.reproduced, supported: proof.supported } : {}),
    },
  };
}
export function parseExperiment(name: string, text: string, origin?: Origin): Plot {
  if (/\.(csv|tsv)$/i.test(name)) {
    const { rows, truncated } = parseDelimitedPreview(text, /\.tsv$/i.test(name) ? "\t" : ",", {
      maxRows: MAX_ROWS + 1,
      maxColumns: 64,
    });
    if (truncated || !rows.length) return invalid();
    return table(
      rows[0]!.map((h) => h.trim()),
      rows.slice(1),
    );
  }
  const data: unknown = JSON.parse(text.replace(/^\uFEFF/, ""));
  if (isRecord(data)) {
    if (
      data.baseline_balanced_accuracy !== undefined ||
      data.proposed_balanced_accuracy !== undefined
    )
      return comparison(data, origin);
    if (Array.isArray(data.transient_samples)) {
      if (
        !data.transient_samples.every(
          (row) => isRecord(row) && isNumber(row.time_s) && isNumber(row.v_out_v),
        )
      )
        return invalid();
      return table(
        ["time_s", "v_out_v"],
        data.transient_samples.map((row) => [row.time_s, row.v_out_v]),
      );
    }
    if (isRecord(data.metrics) && probability(data.metrics.balanced_accuracy)) {
      const accuracy = data.metrics.balanced_accuracy;
      const recall = data.metrics.class_recall;
      return {
        accuracy,
        ...table(
          ["Metric", "Score"],
          [
            ["balanced_accuracy", accuracy],
            ...(Array.isArray(recall) && recall.every(probability)
              ? recall.map((v, i) => ["Recall " + i, v])
              : []),
          ],
        ),
      };
    }
    if (
      data.format === "athena-csv-analysis" &&
      isRecord(data.result) &&
      Array.isArray(data.result.statistics)
    ) {
      const stats = data.result.statistics;
      if (!stats.every(isRecord)) return invalid();
      const fields = ["column", "mean", "min", "max", "count", "missing", "nonNumeric"].filter(
        (f) => stats.some((r) => f in r),
      );
      return table(
        fields,
        stats.map((r) => fields.map((k) => r[k])),
      );
    }
  }
  const input = isRecord(data) && isRecord(data.signal) ? data.signal : data;
  const samples = isRecord(input) ? (input.rows ?? input.results ?? input.data) : input;
  if (Array.isArray(samples) && samples.length && samples.length <= MAX_ROWS) {
    if (samples.every((s) => s === null || isNumber(s)))
      return table(
        ["Value"],
        samples.map((v) => [v]),
      );
    if (!samples.every(isRecord)) return invalid();
    const fields = new Set<string>();
    for (const row of samples) {
      for (const key of Object.keys(row)) fields.add(key);
      if (fields.size > 64) return invalid();
    }
    const keys = [...fields];
    const plot = table(
      keys,
      samples.map((r) => keys.map((k) => r[k])),
    );
    if (fields.has("channel") && fields.has("rms")) {
      const units = new Set(samples.map((r) => r.unit));
      // No common chart scale for rows reported in different units.
      if (units.size > 1) return { ...plot, series: [] };
      const unit = samples[0]!.unit;
      for (const s of plot.series)
        if (s.label.endsWith("rms") && typeof unit === "string")
          s.label = s.label.toUpperCase() + " (" + unit + ")";
      plot.axis = keys.indexOf("channel");
    }
    return plot;
  }
  if (isRecord(input)) {
    // Scalar objects often combine length, area, volume, counts and frequency.
    // Each metric is its own selectable series, with no shared Y scale.
    const keys = Object.keys(input).filter((k) => isNumber(input[k]));
    if (keys.length) return { ...table(keys, [keys.map((key) => input[key])]), axis: -1 };
  }
  return invalid();
}

// Preserve acquisition order and gaps. Numeric X values are projected by
// magnitude. Categorical labels are placed at the centers of equal bands.
export function hasPositiveAxis(plot: Plot, axis: number) {
  const series = plot.series.find((s) => s.column === axis);
  return !!series && !series.invalid && series.values.every((x) => x === null || x > 0);
}
export function coordinates(plot: Plot, yColumn: number, axis: number, logX = false) {
  const series = plot.series.find((s) => s.column === yColumn);
  const xs = plot.series.find((s) => s.column === axis);
  const numeric = xs && xs.invalid === 0;
  const values = series?.values ?? [];
  const px = numeric
    ? logX && hasPositiveAxis(plot, axis)
      ? xs.values.map((x) => (x === null ? null : Math.log10(x)))
      : xs.values
    : values.map((_, i) => i);
  const finite = px.filter(isNumber);
  const start = Math.min(...finite),
    end = Math.max(...finite);
  const x = px.map((v, i) =>
    v === null
      ? null
      : !numeric
        ? 60 + ((i + 0.5) * 400) / px.length
        : end === start
          ? 260
          : 80 + ((v - start) / (end - start)) * 360,
  );
  const runs: number[][] = [];
  let group: number[] | undefined;
  for (let i = 0; i < values.length; i++) {
    if (x[i] === null || values[i] === null) {
      group = undefined;
      continue;
    }
    if (!group) {
      group = [];
      runs.push(group);
    }
    group.push(i);
  }
  return { x, runs, points: runs.flat() };
}
