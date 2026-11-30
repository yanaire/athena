"""Train a fixed CPU model with reproducible preprocessing and held-out evaluation."""
import csv
import json
from pathlib import Path
import runpy

from sklearn.preprocessing import StandardScaler
import torch
from torch import nn

shared = runpy.run_path("iris.py")


def execute(tool, p):
    if tool != "iris_neural_network":
        raise ValueError("unknown recipe")
    seed, epochs = int(p["seed"]), int(p["epochs"])
    torch.set_num_threads(1)
    torch.set_num_interop_threads(1)
    torch.use_deterministic_algorithms(True)
    torch.manual_seed(seed)
    x, y, names, digest, train, validation, test = shared["dataset_split"](seed)
    scaler = StandardScaler().fit(x[train])
    data = torch.tensor(scaler.transform(x), device="cpu", dtype=torch.float32)
    target = torch.tensor(y, device="cpu", dtype=torch.long)
    model = nn.Sequential(nn.Linear(data.shape[1], 16), nn.ReLU(), nn.Linear(16, len(names)))
    loss = nn.CrossEntropyLoss()
    optimizer = torch.optim.Adam(model.parameters(), lr=0.03)
    with open("training.csv", "w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["epoch", "training_loss", "validation_accuracy"])
        for epoch in range(1, epochs + 1):
            optimizer.zero_grad()
            error = loss(model(data[train]), target[train])
            error.backward()
            optimizer.step()
            with torch.no_grad():
                validation_accuracy = (model(data[validation]).argmax(dim=1) == target[validation]).float().mean().item()
            writer.writerow([epoch, error.item(), validation_accuracy])
    with torch.no_grad():
        predictions = model(data[test]).argmax(dim=1).numpy()
    weights = {"format":"athena-iris-cpu-1", "classes":names.tolist(), "mean":scaler.mean_.tolist(),
               "scale":scaler.scale_.tolist(), "layers":[4,16,3], "activation":"relu",
               "parameters":{name:value.tolist() for name,value in model.state_dict().items()}}
    Path("model.json").write_text(json.dumps(weights, allow_nan=False), encoding="utf-8")
    return shared["evaluate"](y[test], predictions, names, train, validation, test, len(y),
                              {"validationAccuracy":validation_accuracy,"datasetSha256":digest,"seed":seed,"epochs":epochs})
