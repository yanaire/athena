import { useGT, useLocale } from "gt-react";
import { useEffect, useState } from "react";
import { ChartNoAxesColumn, ChartSpline, Table2 } from "lucide-react";
import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import { coordinates, hasPositiveAxis, parseExperiment, type Plot } from "./experiment";
import { delta, type Origin } from "./contract";

const pct = (n: number) => (n * 100).toFixed(2) + "%";
const pretty = (n: number) => String(Number(n.toPrecision(6)));

function Chart({ plot }: { plot: Plot }) {
  const gt = useGT();
  const locale = useLocale();
  const v = plot.verification;
  const percent = !!v || plot.accuracy !== undefined;
  const [xAxis, setX] = useState(plot.axis);
  const [yAxis, setY] = useState(plot.series.find((s) => s.column !== plot.axis)?.column ?? -1);
  const [mode, show] = useState<"bar" | "line" | "table">(
    yAxis === -1
      ? "table"
      : plot.series.some((s) => s.column === plot.axis) || plot.rows.length > 16
        ? "line"
        : "bar",
  );
  const [hover, inspect] = useState<number>();
  const [limit, more] = useState(50);
  const series = plot.series.find((s) => s.column === yAxis);
  const [logX, setLogX] = useState(
    plot.keys[xAxis] === "frequency_hz" && hasPositiveAxis(plot, xAxis),
  );
  const { x, runs, points } = coordinates(plot, yAxis, xAxis, logX);
  const name = (i: number) =>
    v ? [gt`Baseline`, gt`Proposed`][i]! : xAxis === -1 ? String(i + 1) : plot.rows[i]![xAxis]!;
  const tickX = (i: number) => {
    const value = plot.series.find((s) => s.column === xAxis)?.values[i];
    if (typeof value !== "number") return name(i).length > 9 ? name(i).slice(0, 8) + "…" : name(i);
    return value.toLocaleString(locale, {
      maximumSignificantDigits: 3,
      notation:
        Math.abs(value) > 9999 || (Math.abs(value) > 0 && Math.abs(value) < 0.001)
          ? "scientific"
          : "standard",
    });
  };
  const label = v ? gt`Balanced accuracy` : percent ? gt`Score` : (series?.label ?? gt`Table`);
  const values = series?.values ?? [];
  const valid = values.filter((v) => v !== null);
  const format = percent ? pct : pretty;
  const min = valid.length ? Math.min(...valid) : 0,
    max = valid.length ? Math.max(...valid) : 0;
  const lo = percent
    ? 0
    : mode === "bar"
      ? Math.min(0, min)
      : min === max
        ? min - Math.abs(min || 1) / 2
        : min;
  const hi = percent
    ? 1
    : mode === "bar"
      ? Math.max(0, max)
      : min === max
        ? max + Math.abs(max || 1) / 2
        : max;
  const span = hi - lo || 1;
  const y = (n: number) => 185 - ((n - lo) / span) * 160;
  const focus = hover !== undefined && points.includes(hover) ? hover : points.at(-1);
  const sorted = [...points].sort((a, b) => x[a]! - x[b]!);
  const ticks = sorted.filter(
    (p, i) =>
      i === 0 ||
      i === sorted.length - 1 ||
      (i % Math.ceil(sorted.length / 5) === 0 &&
        x[p]! - x[sorted[0]!]! > 65 &&
        x[sorted.at(-1)!]! - x[p]! > 65),
  );
  const labels = ticks.reduce<number[]>((a, i) => {
    if (!a.length || x[i]! - x[a.at(-1)!]! > 65) a.push(i);
    return a;
  }, []);
  const width = Math.min(
    90,
    280 / Math.max(1, values.length),
    ...sorted.slice(1).map((p, i) => Math.max(0, (x[p]! - x[sorted[i]!]!) * 0.8)),
  );
  const canBar = values.length <= 100 && width >= 2;
  const chart = mode === "bar" && !canBar ? "line" : mode;
  const cell = (value: string, j: number, i: number) => (v && j === 0 ? name(i) : value);
  return (
    <div className="min-h-0 flex-1 overflow-auto p-4 text-xs @min-[560px]:p-6">
      <div className="flex flex-wrap items-center gap-1">
        <h3 className="mr-auto truncate text-sm font-medium">{label}</h3>
        {(
          [
            ["bar", ChartNoAxesColumn, gt`Bars`],
            ["line", ChartSpline, gt`Line`],
            ["table", Table2, gt`Table`],
          ] as const
        ).map(([key, Icon, text]) => (
          <Button
            key={key}
            size="icon-sm"
            disabled={key !== "table" && (!series || (key === "bar" && !canBar))}
            variant={chart === key ? "secondary" : "ghost-muted"}
            aria-pressed={chart === key}
            aria-label={text}
            title={text}
            onClick={() => show(key)}
          >
            <Icon />
          </Button>
        ))}
      </div>
      {v && (
        <div className="my-4 grid grid-cols-3 gap-2 tabular-nums">
          {[gt`Baseline`, gt`Proposed`, gt`Change`].map((k, i) => (
            <div key={k}>
              <div className="text-muted-foreground">{k}</div>
              <div className="mt-1 text-base font-semibold tracking-tight @min-[460px]:text-xl">
                {[pct(v.baseline), pct(v.proposed), delta(v.proposed - v.baseline, locale)][i]}
              </div>
            </div>
          ))}
        </div>
      )}
      {!percent && series && (
        <div className="my-3 flex flex-wrap items-center gap-2">
          <label className="flex min-w-0 items-center gap-1.5 text-muted-foreground">
            {gt`X axis`}
            <select
              className="max-w-40 rounded-md border bg-background px-2 py-1 text-foreground"
              value={xAxis}
              onChange={(e) => {
                const next = Number(e.target.value);
                setX(next);
                setLogX(plot.keys[next] === "frequency_hz" && hasPositiveAxis(plot, next));
                if (next === yAxis) setY(plot.series.find((s) => s.column !== next)!.column);
                inspect(undefined);
              }}
            >
              <option value={-1}>{gt`Row number`}</option>
              {plot.keys.map((k, i) => (
                <option key={k} value={i} disabled={plot.series.length === 1 && i === yAxis}>
                  {k}
                </option>
              ))}
            </select>
          </label>
          {hasPositiveAxis(plot, xAxis) && mode !== "table" && (
            <Button
              size="compact"
              aria-label={gt`Logarithmic X axis`}
              variant={logX ? "secondary" : "ghost"}
              aria-pressed={logX}
              onClick={() => {
                setLogX(!logX);
                inspect(undefined);
              }}
            >{gt`Logarithmic X axis`}</Button>
          )}
          {plot.series.length > 1 &&
            plot.series.map((s) =>
              s.column === xAxis ? null : (
                <Button
                  key={s.column}
                  size="compact"
                  variant={s.column === yAxis ? "secondary" : "ghost"}
                  aria-pressed={s.column === yAxis}
                  onClick={() => {
                    setY(s.column);
                    inspect(undefined);
                  }}
                >
                  <span className="max-w-36 truncate">{s.label}</span>
                </Button>
              ),
            )}
        </div>
      )}
      {!percent && series && (
        <div className="mb-3 flex flex-wrap gap-3 text-muted-foreground tabular-nums">
          <span>
            {gt`Valid`} {valid.length}
          </span>
          <span>
            {gt`Missing`} {series.missing}
          </span>
          {series.invalid > 0 && (
            <span>
              {gt`Non-numeric`} {series.invalid}
            </span>
          )}
          {points.length < valid.length && (
            <span>
              {gt`Missing X values`} {valid.length - points.length}
            </span>
          )}
        </div>
      )}
      {chart === "table" || focus === undefined ? (
        <div className="mt-2 overflow-auto rounded-lg border">
          <table className="w-full text-left tabular-nums select-text">
            <thead>
              <tr className="bg-muted/60">
                <th className="p-2">#</th>
                {plot.keys.map((k, j) => (
                  <th key={k} className="p-2 whitespace-nowrap">
                    {percent ? (j === 0 ? gt`Metric` : label) : k}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {plot.rows.slice(0, limit).map((row, i) => (
                <tr key={"row-" + String(i + 1)} className="border-t">
                  <th scope="row" className="p-2 text-muted-foreground">
                    {i + 1}
                  </th>
                  {row.map((value, j) => (
                    <td key={plot.keys[j]} className="max-w-96 p-2 break-words whitespace-pre-wrap">
                      {value.trim() ? (
                        cell(value, j, i)
                      ) : (
                        <span className="text-muted-foreground" aria-label={gt`Missing`}>
                          ∅
                        </span>
                      )}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
          {limit < plot.rows.length && (
            <Button
              size="compact"
              variant="ghost"
              onClick={() => more(limit + 50)}
            >{gt`More`}</Button>
          )}
        </div>
      ) : (
        <div className="mt-3 rounded-xl border border-border/60 bg-muted/15 p-2">
          <svg
            role="img"
            aria-label={label}
            className="w-full select-none"
            viewBox="0 0 500 222"
            onPointerLeave={() => inspect(undefined)}
            onPointerMove={(e) => {
              const box = e.currentTarget.getBoundingClientRect();
              const cursor = ((e.clientX - box.left) * 500) / box.width;
              inspect(
                points.reduce((closest, n) =>
                  Math.abs(x[n]! - cursor) < Math.abs(x[closest]! - cursor) ? n : closest,
                ),
              );
            }}
          >
            {[0, 0.25, 0.5, 0.75, 1].map((portion) => {
              const tick = lo + span * portion;
              return (
                <g key={portion}>
                  <line
                    x1="60"
                    x2="460"
                    y1={y(tick)}
                    y2={y(tick)}
                    stroke="currentColor"
                    opacity=".12"
                  />
                  <text
                    x="53"
                    y={y(tick) + 4}
                    textAnchor="end"
                    fill="currentColor"
                    opacity=".68"
                    fontSize="11"
                  >
                    {percent
                      ? Math.round(tick * 100) + "%"
                      : tick.toLocaleString(locale, {
                          notation: "compact",
                          maximumSignificantDigits: 3,
                        })}
                  </text>
                </g>
              );
            })}
            {chart === "line" ? (
              <>
                {runs.map((run) =>
                  run.length === 1 ? (
                    <circle
                      key={run[0]}
                      cx={x[run[0]!]!}
                      cy={y(values[run[0]!]!)}
                      r="3"
                      fill="var(--color-primary)"
                    />
                  ) : (
                    <polyline
                      key={run[0]}
                      fill="none"
                      stroke="var(--color-primary)"
                      strokeWidth="2"
                      strokeLinejoin="round"
                      points={run.map((i) => x[i] + "," + y(values[i]!)).join(" ")}
                    />
                  ),
                )}
                <line
                  x1={x[focus]!}
                  x2={x[focus]!}
                  y1="25"
                  y2="185"
                  stroke="currentColor"
                  opacity=".3"
                  strokeDasharray="3 4"
                />
                <circle
                  cx={x[focus]!}
                  cy={y(values[focus]!)}
                  r="4"
                  fill="var(--color-primary)"
                  stroke="var(--color-background)"
                />
              </>
            ) : (
              points.map((i) => {
                const n = values[i]!;
                return (
                  <rect
                    key={i}
                    x={x[i]! - width / 2}
                    width={width}
                    y={Math.min(y(n), y(0))}
                    height={Math.abs(y(n) - y(0))}
                    rx={Math.min(5, width / 4)}
                    opacity={hover !== undefined && hover !== i ? 0.55 : 1}
                    fill={
                      v && i === 0
                        ? "var(--color-muted-foreground)"
                        : v?.supported
                          ? "var(--color-success)"
                          : "var(--color-primary)"
                    }
                  />
                );
              })
            )}
            {labels.map((i) => (
              <text
                key={i}
                x={Math.min(455, x[i]!)}
                y="207"
                textAnchor="middle"
                fill="currentColor"
                fontSize="12"
              >
                {tickX(i)}
              </text>
            ))}
          </svg>
          <div className="mx-2 flex justify-between gap-4 border-t px-1 pt-2 pb-1 font-mono text-xs">
            <span className="truncate">{name(focus)}</span>
            <b>{format(values[focus]!)}</b>
          </div>
        </div>
      )}
      {v ? (
        <>
          {v.conflict && (
            <p
              role="alert"
              className="mt-3 rounded-lg border border-warning/40 bg-warning/5 p-3 leading-relaxed"
            >
              {gt`The file's verdict conflicts with its numbers. The threshold below is recalculated.`}
            </p>
          )}
          <dl className="mt-3 divide-y divide-border/60">
            {v.minimum !== undefined && (
              <div className="flex justify-between py-3">
                <dt>{gt`Minimum gain`}</dt>
                <dd>{delta(v.minimum, locale)}</dd>
              </div>
            )}
            {v.meets !== undefined && (
              <div className="flex justify-between py-3">
                <dt>{gt`Calculated change`}</dt>
                <dd>{v.meets ? gt`Threshold met` : gt`Below threshold`}</dd>
              </div>
            )}
            <div className="flex justify-between py-3">
              <dt>{gt`Independent replay`}</dt>
              <dd>
                {v.replay === undefined ? gt`Unverified` : v.replay ? gt`Matched` : gt`Mismatch`}
              </dd>
            </div>
            {v.supported !== undefined && (
              <div className="flex justify-between py-3">
                <dt>{gt`Hypothesis supported`}</dt>
                <dd>{v.supported ? gt`Yes` : gt`No`}</dd>
              </div>
            )}
          </dl>
        </>
      ) : (
        series && (
          <div className="my-4 flex flex-wrap justify-between gap-2 text-muted-foreground">
            <span>
              {gt`Min`} {format(min)}
            </span>
            <span>
              {gt`Max`} {format(max)}
            </span>
          </div>
        )
      )}
    </div>
  );
}

export default function ExperimentView({
  blob,
  name,
  origin,
}: {
  blob: Blob;
  name: string;
  origin: Origin | undefined;
}) {
  const [plot, setPlot] = useState<Plot | null>();
  const gt = useGT();
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Decode a selected immutable edition once, ignoring stale reads on unmount.
  useEffect(() => {
    let live = true;
    void blob
      .text()
      .then((text) => {
        if (live) setPlot(parseExperiment(name, text, origin));
      })
      .catch(() => {
        if (live) setPlot(null);
      });
    return () => {
      live = false;
    };
  }, [blob, name, origin]);
  if (plot === null) return <p role="alert">{gt`Cannot read measurements.`}</p>;
  return plot ? (
    <Chart plot={plot} />
  ) : (
    <div className="m-auto">
      <Spinner size="lg" />
    </div>
  );
}
