import hashlib
import json
from math import fsum
import random


def seed_for(config, scope):
    key = f"{config['version']}/{config['dataset']}/{config['seed']}/{scope}"
    return hashlib.sha256(key.encode("ascii")).digest()


def noise(rng):
    return fsum(rng.random() for _ in range(6)) - 3.0


def make_dataset(config):
    signal = config["dataset"] == "signal"
    rng = random.Random(seed_for(config, "dataset"))
    records = []
    for group in range(config["groups"]):
        offset = 0.6 * noise(rng)
        samples = config["samples_per_group"]
        count_positive = samples * (2 + group % 3) // 6
        positive = set(sorted(range(samples), key=lambda _: rng.random())[:count_positive])
        for sample in range(samples):
            actual = int(sample in positive)
            direction = 2 * actual - 1
            if signal:
                sample_offset = 0.3 * noise(rng)
                features = [
                    offset + sample_offset + 0.38 * direction
                    + (0.5, 0.0, -0.5, 0.0)[point % 4] + 1.4 * noise(rng)
                    for point in range(24)
                ]
            else:
                features = [
                    offset + weight * direction + noise(rng)
                    for weight in (0.12, 0.55, 0.55, 0.55)
                ]
            records.append((group, sample, actual, features))
    return records


def features_for(dataset, method, values):
    if method == "baseline":
        return values[:1]
    if dataset == "signal":
        return [fsum(values) / len(values)]
    return values


def evaluate(dataset, method, train, test):
    training_features = [[], []]
    for _, _, actual, values in train:
        training_features[actual].append(features_for(dataset, method, values))
    centroids = [
        [fsum(column) / len(rows) for column in zip(*rows)]
        for rows in training_features
    ]
    predictions = []
    for group, sample, actual, raw in test:
        features = features_for(dataset, method, raw)
        distances = [
            fsum((x - center) * (x - center) for x, center in zip(features, centroid))
            for centroid in centroids
        ]
        predictions.append(dict(group=group, sample=sample, actual=actual,
                                predicted=int(distances[1] < distances[0])))
    return dict(method=method, rows=predictions)


def run(config, methods):
    group_ids = range(config["groups"])
    ranked = sorted(group_ids, key=lambda group: seed_for(config, f"split/{group}"))
    test_ids = set(ranked[:len(ranked) // 4])
    records = make_dataset(config)
    encoded = json.dumps(records, separators=(",", ":"), allow_nan=False).encode("ascii")
    train = [row for row in records if row[0] not in test_ids]
    test = [row for row in records if row[0] in test_ids]
    return dict(dataset_sha256=hashlib.sha256(encoded).hexdigest(),
                train_groups=[group for group in group_ids if group not in test_ids],
                test_groups=sorted(test_ids),
                results=[evaluate(config["dataset"], method, train, test) for method in methods])
