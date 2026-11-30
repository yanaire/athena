"""Frozen dataset, stratified splits and held-out metrics shared by both Iris classifiers."""
import csv
import hashlib

import numpy as np
from sklearn.datasets import load_iris
from sklearn.metrics import confusion_matrix
from sklearn.model_selection import train_test_split


def dataset_split(seed):
    data = load_iris()
    x, y = data.data, data.target
    data_hash = hashlib.sha256(x.astype("<f8").tobytes() + y.astype("<i8").tobytes()).hexdigest()
    development, test = train_test_split(np.arange(len(y)), test_size=0.2, random_state=seed, stratify=y)
    train, validation = train_test_split(development, test_size=0.25, random_state=seed, stratify=y[development])
    return x, y, data.target_names, data_hash, train, validation, test


def evaluate(labels, predictions, names, train, validation, test, total, metrics):
    accuracy = float(np.mean(labels == predictions))
    matrix = confusion_matrix(labels, predictions, labels=np.arange(len(names)))
    with open("confusion.csv", "w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["actual/predicted", *names])
        writer.writerows((name, *row) for name, row in zip(names, matrix))
    return {"testAccuracy": accuracy, "trainSamples": len(train), "validationSamples": len(validation),
            "testSamples": len(test), **metrics}, [
        {"metric": "distinct split rows", "actual": len(set(train) | set(validation) | set(test)),
         "expected": total, "absoluteTolerance": 0},
        {"metric": "held-out confusion matrix accuracy", "actual": accuracy,
         "expected": float(np.trace(matrix) / matrix.sum()), "absoluteTolerance": 1e-12},
    ]
