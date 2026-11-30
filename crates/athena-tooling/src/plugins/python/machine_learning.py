"""Reproducible baseline classifier for the versioned scikit-learn Iris dataset."""
import runpy

from sklearn.linear_model import LogisticRegression
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler

shared = runpy.run_path("iris.py")


def execute(tool, p):
    if tool != "iris_baseline":
        raise ValueError("unknown recipe")
    seed = int(p["seed"])
    x, y, names, digest, train, validation, test = shared["dataset_split"](seed)
    classifier = make_pipeline(StandardScaler(), LogisticRegression(random_state=seed, max_iter=1000))
    classifier.fit(x[train], y[train])
    metrics = {"validationAccuracy": float(classifier.score(x[validation], y[validation])),
               "datasetSha256": digest, "seed": seed}
    return shared["evaluate"](y[test], classifier.predict(x[test]), names, train, validation, test, len(y), metrics)
