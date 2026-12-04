"""Notebook cell used by the opt-in synthetic EMG acceptance test."""
import hashlib
import io
import json
from pathlib import Path

import numpy as np
from scipy.signal import butter, sosfiltfilt
from sklearn.linear_model import LogisticRegression
from sklearn.metrics import accuracy_score, balanced_accuracy_score, confusion_matrix
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler

edition = max(
    Path("inputs").glob("dataset-synthetic-emg-v*.csv"),
    key=lambda path: int(path.stem.rsplit("-v", 1)[1]),
)
raw = edition.read_bytes()
rows = np.genfromtxt(
    io.BytesIO(raw), delimiter=",", names=True, encoding="ascii",
    dtype=[("subject", "U3"), ("trial", "i4"), ("label", "i4"),
           ("sample", "i4"), ("emg_mv", "f8")],
)
train_subjects = ["S01", "S02", "S03", "S04", "S05"]
test_subjects = ["S06", "S07", "S08"]
assert not set(train_subjects) & set(test_subjects)
assert set(rows["subject"]) == set(train_subjects + test_subjects)

bandpass = butter(4, [20, 150], fs=1000, btype="bandpass", output="sos")
features, labels, subjects, trials = [], [], [], []
for subject in sorted(set(rows["subject"])):
    for trial in range(4):
        window = rows[(rows["subject"] == subject) & (rows["trial"] == trial)]
        assert np.array_equal(window["sample"], np.arange(192))
        assert len(set(window["label"])) == 1
        signal = sosfiltfilt(bandpass, window["emg_mv"])
        assert np.isfinite(signal).all()
        features.append([np.sqrt(np.mean(signal ** 2)), np.mean(np.abs(signal))])
        labels.append(int(window["label"][0]))
        subjects.append(str(subject))
        trials.append(trial)

x, y = np.asarray(features), np.asarray(labels)
train = np.isin(subjects, train_subjects)
test = np.isin(subjects, test_subjects)
assert np.all(train ^ test) and sum(train) == 20 and sum(test) == 12
model = make_pipeline(StandardScaler(), LogisticRegression(random_state=1729))
model.fit(x[train], y[train])
predicted = model.predict(x[test])
predictions = [
    {"subject": subjects[index], "trial": trials[index], "prediction": int(label)}
    for index, label in zip(np.flatnonzero(test), predicted, strict=True)
]
print(json.dumps({
    "source_sha256": hashlib.sha256(raw).hexdigest(),
    "train_subjects": train_subjects,
    "test_subjects": test_subjects,
    "predictions": predictions,
    "accuracy": accuracy_score(y[test], predicted),
    "balanced_accuracy": balanced_accuracy_score(y[test], predicted),
    "confusion": confusion_matrix(y[test], predicted, labels=[0, 1]).tolist(),
}, sort_keys=True, separators=(",", ":")))
