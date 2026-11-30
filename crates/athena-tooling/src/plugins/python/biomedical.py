"""Physiological signal and imaging recipes for local research."""
import csv
import math
from pathlib import Path
import runpy

import numpy as np

_shared = runpy.run_path("signal.py")
check, channel, spectrum = (_shared[n] for n in ("check", "channel", "spectrum"))


def save(header, rows):
    with open("signal.csv", "w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(header)
        writer.writerows(rows)


def ecg(bpm):
    import neurokit2 as nk

    rate = 250
    signal = nk.ecg_simulate(duration=12, sampling_rate=rate, heart_rate=bpm, noise=0.005, random_state=41)
    clean = nk.ecg_clean(signal, sampling_rate=rate)
    _, info = nk.ecg_peaks(clean, sampling_rate=rate)
    peaks = np.asarray(info["ECG_R_Peaks"])
    if len(peaks) < 3:
        raise ValueError("insufficient detected R peaks")
    estimated = 60 * rate / float(np.median(np.diff(peaks)))
    save(["time_s", "raw", "clean"], zip(np.arange(len(signal)) / rate, signal, clean))
    return {"estimatedBpm": estimated, "samplingHz": rate, "peaks": len(peaks)}, [check("synthetic heart rate (bpm)", estimated, bpm, 4.0)]


def emg(parameters):
    import neurokit2 as nk

    signal = channel(parameters)
    hz = parameters["samplingHz"]
    if hz <= 200 or len(signal) < 64:
        raise ValueError("The 100 Hz high-pass requires at least 64 samples above 200 Hz")
    clean = nk.emg_clean(signal, sampling_rate=hz)
    rms = float(np.sqrt(np.mean(np.square(clean))))
    independent = math.sqrt(math.fsum(float(x)**2 for x in clean) / len(clean))
    _, _, peak, energy = spectrum(clean, hz)
    start = int(parameters["startSample"])
    origin = parameters["timeOriginSeconds"]
    save(["time_s", "raw", "clean"], zip(origin + (start + np.arange(len(clean))) / hz, signal, clean))
    content = {"rms": rms, "peakHz": peak, "samplingHz": hz, "samples": len(clean), "unit": parameters["unit"],
               "filter": {"family":"Butterworth", "order":4, "highPassHz":100, "forwardBackward":True,
                          "detrendOrder":0}}
    return content, [check("EMG RMS", rms, independent, max(1e-12, rms * 1e-10)), energy]


def eeg(parameters):
    from mne.time_frequency import psd_array_welch

    signal = channel(parameters)
    hz = parameters["samplingHz"]
    window = min(1024, len(signal))
    power, frequency = psd_array_welch(signal, sfreq=hz, n_fft=window, n_per_seg=window, verbose="ERROR")
    peak = float(frequency[1 + np.argmax(power[1:])])
    _, _, independent, _ = spectrum(signal, hz)
    save(["frequency_hz", "power_spectral_density"], zip(frequency, power))
    return {"peakHz": peak, "samplingHz": hz, "samples": len(signal), "unit": parameters["unit"]}, [
        check("dominant frequency (Hz)", peak, independent, hz / window + 1e-12)
    ]


def wfdb_reference():
    import wfdb

    hz = 250
    names = ["Lead_I", "Lead_II"]
    t = np.arange(hz) / hz
    samples = np.column_stack([np.sin(2 * np.pi * 7 * t), np.cos(2 * np.pi * 11 * t)])
    positions = np.array([12, 144], dtype=int)
    wfdb.wrsamp("reference", fs=hz, units=["mV", "mV"], sig_name=names, p_signal=samples, fmt=["16", "16"])
    wfdb.wrann("reference", "atr", sample=positions, symbol=["N", "N"])
    record = wfdb.rdrecord("reference")
    annotations = wfdb.rdann("reference", "atr")
    save(["time_s", *record.sig_name], zip(t, *record.p_signal.T))
    return {"samplingHz":record.fs, "samples":record.sig_len, "channels":record.sig_name, "annotations":len(annotations.sample)}, [
        check("WFDB sampling frequency", record.fs, hz, 0),
        check("WFDB quantization maximum error (mV)", np.max(np.abs(record.p_signal - samples)), 0, 4e-5),
        check("WFDB annotation index equality", np.array_equal(annotations.sample, positions), 1, 0),
    ]


def nifti_slice(index):
    import nibabel as nib
    from PIL import Image

    image = nib.Nifti1Image.from_bytes(Path("input").read_bytes())
    shape = image.shape
    if len(shape) != 3 or any(not 1 <= size <= 512 for size in shape) or index >= shape[2]:
        raise ValueError("expected a bounded 3D NIfTI-1 image and valid axial index")
    data = np.asarray(image.dataobj[:, :, index], dtype=float)
    if not np.isfinite(data).all():
        raise ValueError("nonfinite imaging sample")
    minimum, maximum = np.min(data), np.max(data)
    display = np.zeros_like(data) if minimum == maximum else 255 * (data - minimum) / (maximum - minimum)
    Image.fromarray(display.T[::-1].astype(np.uint8)).save("slice.png")
    space, time = image.header.get_xyzt_units()
    mean = float(np.mean(data))
    return {"shape": list(shape), "voxelSize": [float(x) for x in image.header.get_zooms()], "index": index,
            "sliceMean": mean, "spaceUnit": space, "timeUnit": time}, [
                check("slice mean", mean, math.fsum(map(float, data.ravel())) / data.size, max(1e-12, abs(mean) * 1e-10))
            ]


def execute(tool, parameters):
    if tool == "ecg_benchmark":
        return ecg(parameters["bpm"])
    if tool == "emg_features":
        return emg(parameters)
    if tool == "eeg_psd":
        return eeg(parameters)
    if tool == "wfdb_benchmark":
        return wfdb_reference()
    if tool == "nifti_slice":
        return nifti_slice(int(parameters["index"]))
    raise ValueError("unknown recipe")
