"""Numerical recipes over structured data. No source text is evaluated."""
import csv
import math
import runpy

import numpy as np

_shared = runpy.run_path("signal.py")
check, channel, spectrum = (_shared[n] for n in ("check", "channel", "spectrum"))


def save_series(header, rows, x, y, xlabel, ylabel):
    with open("series.csv", "w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(header)
        writer.writerows(rows)
    save_plot(x,y,xlabel,ylabel,"linear")


def save_plot(x, y, xlabel, ylabel, scale):
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    fig, ax = plt.subplots(figsize=(6.4, 3.6), layout="constrained")
    line, = ax.plot(x, y, color="#265a96", linewidth=1.5)
    ax.set(xlabel=xlabel, ylabel=ylabel)
    ax.set_xscale(scale)
    ax.grid(True, alpha=0.22)
    fig.savefig("figure.png", dpi=220)
    plt.close(fig)
    return len(line.get_xdata())


def plot_csv(parameters):
    import pandas as pd

    p = parameters
    columns = pd.read_csv("input", usecols=[p["xColumn"],p["yColumn"]], nrows=20_001)
    x = pd.to_numeric(columns[p["xColumn"]],errors="raise").to_numpy()
    y = pd.to_numeric(columns[p["yColumn"]],errors="raise").to_numpy()
    if not 2 <= len(x) <= 20_000 or not np.isfinite(x).all() or not np.isfinite(y).all():
        raise ValueError("bounded finite observations required")
    if p["xScale"] == "log" and np.any(x <= 0):
        raise ValueError("positive x values required for log axis")
    drawn = save_plot(x,y,f"{p['xColumn']} ({p['xUnit']})",f"{p['yColumn']} ({p['yUnit']})",p["xScale"])
    return {"points":len(x),"xMinimum":float(np.min(x)),"xMaximum":float(np.max(x))}, [
        check("plotted observations",drawn,len(x),0)
    ]


def multiply(left, right):
    a, b = np.asarray(left, dtype=float), np.asarray(right, dtype=float)
    product = a @ b
    reference = [[math.fsum(float(a[i, k]) * float(b[k, j]) for k in range(a.shape[1]))
                  for j in range(b.shape[1])] for i in range(a.shape[0])]
    # Account for forward error on each dot product, including cancellation.
    scale = float(np.max(np.abs(a))) * float(np.max(np.abs(b))) * a.shape[1]
    residual = float(np.max(np.abs(product - reference)))
    return product.tolist(), check("matrix maximum absolute error", residual, 0, max(1e-12, 1e-14 * scale))


def solve_decay(rate, initial, duration):
    from scipy.integrate import solve_ivp

    time = np.linspace(0, duration, 201)
    solve = solve_ivp(lambda _, y: -rate * y, (0, duration), [initial], t_eval=time,
                      rtol=1e-10, atol=1e-12)
    if not solve.success or solve.y.shape != (1, len(time)):
        raise ValueError("incomplete solve")
    actual = solve.y[0]
    reference = initial * np.exp(-rate * time)
    residual = np.max(np.abs(actual - reference))
    return time, actual, reference, check("ODE maximum absolute error", residual, 0, max(1e-10, abs(initial) * 1e-8))


def polynomial(coefficients):
    import sympy as sp

    x = sp.Symbol("x")
    expression = sp.Add(*(int(c) * x**i for i, c in enumerate(coefficients)))
    derivative = sp.diff(expression, x)
    integral = sp.integrate(expression, x)
    expected_derivative = sum(i * int(c) * x**(i - 1) for i, c in enumerate(coefficients) if i)
    expected_integral = sum(sp.Rational(int(c), i + 1) * x**(i + 1) for i, c in enumerate(coefficients))
    consistent = sp.expand(derivative - expected_derivative) == 0 and sp.expand(integral - expected_integral) == 0
    return {"derivative": str(derivative), "integral": str(integral), "derivativeLatex": sp.latex(derivative),
            "integralLatex": sp.latex(integral)}, check("symbolic coefficient identity", int(consistent), 1, 0)


def summarize_csv(column):
    import pandas as pd
    import polars as pl

    pandas = pd.read_csv("input", usecols=[column], nrows=100_001, dtype=str, keep_default_na=False)
    values = pd.to_numeric(pandas[column].replace("", None), errors="raise").dropna()
    if not 2 <= len(values) <= len(pandas) <= 100_000 or not np.isfinite(values.to_numpy()).all():
        raise ValueError("requires bounded finite data and at least two observations")
    independent = pl.read_csv("input", columns=[column], n_rows=100_001, infer_schema=False)
    series = independent[column].cast(pl.Float64).drop_nulls()
    if len(series) != len(values) or independent.height != len(pandas):
        raise ValueError("CSV readers disagree on row counts")
    mean, std = float(values.mean()), float(values.std(ddof=1))
    result = {"rows": len(pandas), "finiteCount": len(values), "missingCount": len(pandas) - len(values),
              "mean": mean, "sampleStd": std, "min": float(values.min()), "max": float(values.max())}
    return result, [check("mean", mean, series.mean(), max(1e-12, abs(mean) * 1e-10)),
                    check("sample standard deviation", std, series.std(ddof=1), max(1e-12, std * 1e-10))]


def benchmark():
    matrix, matrix_check = multiply([[1, 2, 3], [4, 5, 6]], [[7, 8], [9, 10], [11, 12]])
    _, decay, _, ode_check = solve_decay(2, 1, 1)
    t = np.arange(256) / 256
    hz, amplitude, peak, fft_check = spectrum(np.sin(2 * np.pi * 32 * t), 256)
    numbers = np.asarray([2, 4, 6, 8], dtype=float)
    mean, std = np.mean(numbers), np.std(numbers, ddof=1)
    symbolic, symbol_check = polynomial([0, 2, 0, 1])
    save_series(["frequency_hz", "amplitude"], zip(hz, amplitude), hz, amplitude,
                "Frequency (Hz)", "Amplitude (relative)")
    return {"matrix": matrix, "odeFinal": decay[-1], "fftPeakHz": peak, "mean": mean, "sampleStd": std,
            **symbolic}, [matrix_check, ode_check, fft_check, symbol_check,
                         check("FFT peak in Hz", peak, 32, 1e-12), check("sample mean", mean, 5, 1e-12),
                         check("sample standard deviation", std, math.sqrt(20/3), 1e-12)]


def execute(tool, p):
    if tool == "benchmark":
        return benchmark()
    if tool == "matrix_multiply":
        matrix, verification = multiply(p["left"], p["right"])
        return {"product": matrix}, [verification]
    if tool == "solve_decay":
        time, value, analytic, verification = solve_decay(p["rate"], p["initial"], p["durationSeconds"])
        save_series(["time_s", "value", "analytic"], zip(time, value, analytic), time, value,
                    "Time (s)", "Solution value")
        return {"finalValue": value[-1], "finalTimeSeconds": time[-1]}, [verification]
    if tool == "polynomial_calculus":
        symbolic, verification = polynomial(p["coefficients"])
        return symbolic, [verification]
    if tool == "summarize_csv":
        return summarize_csv(p["column"])
    if tool == "signal_spectrum":
        signal = channel(p)
        hz, amplitude, peak, verification = spectrum(signal, p["samplingHz"])
        save_series(["frequency_hz", "amplitude"], zip(hz, amplitude), hz, amplitude,
                    "Frequency (Hz)", f"Amplitude ({p['unit']})")
        return {"peakHz": peak, "samplingHz": p["samplingHz"], "samples": len(signal), "unit": p["unit"]}, [verification]
    if tool == "plot_csv":
        return plot_csv(p)
    raise ValueError("unknown recipe")
