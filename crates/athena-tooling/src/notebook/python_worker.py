"""Private, line-framed worker for trusted local Athena notebook sessions."""
import ast
import base64
import codecs
import importlib.metadata
import importlib.util
import io
import json
import os
import platform
import random
import sys
import threading
import traceback

# Darwin cannot reliably enforce RLIMIT_AS for native Python packages.
if sys.platform.startswith("linux"):
    import resource

    limit = int(sys.argv[1])
    _, hard = resource.getrlimit(resource.RLIMIT_AS)
    limit = limit if hard == resource.RLIM_INFINITY else min(limit, hard)
    resource.setrlimit(resource.RLIMIT_AS, (limit, limit))
root = os.getcwd()
protocol = os.fdopen(os.dup(1), "w", encoding="utf-8", buffering=1)
requests = os.fdopen(os.dup(0), "r", encoding="utf-8")
with open(os.devnull, "r+b") as null:
    for fd in (0, 1, 2):
        os.dup2(null.fileno(), fd)
lock = threading.Lock()


def emit(kind, **data):
    line = json.dumps(dict(event=kind, **data), ensure_ascii=True, allow_nan=False)
    with lock:
        protocol.write(line + "\n")


def environment():
    versions = {}
    for package in ("numpy", "scipy", "matplotlib", "pandas", "scikit-learn", "sympy"):
        name = "sklearn" if package == "scikit-learn" else package
        if importlib.util.find_spec(name):
            try:
                versions[package] = importlib.metadata.version(package)
            except importlib.metadata.PackageNotFoundError:
                pass
    return dict(python_version=platform.python_version(), package_versions=versions)


def pump(fd, stream):
    decoder = codecs.getincrementaldecoder("utf-8")("replace")
    with os.fdopen(fd, "rb", buffering=0) as reader:
        while True:
            chunk = reader.read(8192)
            text = decoder.decode(chunk, final=not chunk)
            if text:
                emit("stream", stream=stream, text=text)
            if not chunk:
                break


class Capture:
    """Capture Python and native libraries writing to file descriptors 1 and 2."""
    def __enter__(self):
        self.readers = []
        for fd, name in ((1, "stdout"), (2, "stderr")):
            reader, writer = os.pipe()
            os.dup2(writer, fd)
            os.close(writer)
            thread = threading.Thread(target=pump, args=(reader, name), daemon=True)
            thread.start()
            self.readers.append(thread)

    def __exit__(self, *_):
        sys.stdout.flush()
        sys.stderr.flush()
        with open(os.devnull, "wb") as null:
            for fd in (1, 2):
                os.dup2(null.fileno(), fd)
        for thread in self.readers:
            thread.join()


def execute(source):
    module = ast.parse(source, filename="<cell>")
    tail = module.body.pop() if module.body and isinstance(module.body[-1], ast.Expr) else None
    with Capture():
        exec(compile(module, "<cell>", "exec"), namespace)
        result = eval(compile(ast.Expression(tail.value), "<cell>", "eval"), namespace) if tail else None
    if result is not None:
        namespace["_"] = result
        pandas = sys.modules.get("pandas")
        if pandas and isinstance(result, pandas.DataFrame):
            emit("table", table=json.loads(result.to_json(orient="split", date_format="iso",
                                                          double_precision=15)))
        else:
            emit("stream", stream="result", text=repr(result))
    pyplot = sys.modules.get("matplotlib.pyplot")
    if pyplot:
        for number in pyplot.get_fignums():
            figure = pyplot.figure(number)
            buf = io.BytesIO()
            figure.savefig(buf, format="png")
            emit("png", data=base64.b64encode(buf.getvalue()).decode("ascii"))
            pyplot.close(figure)


def variables():
    items = []
    for name, value in sorted(namespace.items()):
        if name.startswith("_"):
            continue
        shape = getattr(value, "shape", None)
        dims = list(shape) if isinstance(shape, tuple) and all(type(n) is int for n in shape) else None
        kind = type(value).__name__
        if type(value) in (int, float, str, bool, type(None)):
            summary = repr(value[:150] if type(value) is str else value)[:160]
        elif type(value) in (list, tuple, dict, set):
            summary = f"{len(value)} items"
        else:
            summary = kind if dims is None else f"{kind} {dims}"
        items.append(dict(name=name, type_name=kind, shape=dims, summary=summary))
    return items


env = environment()
if sys.argv[2] == "probe":
    emit("ready", **env)
    sys.exit(0)
seed = int(sys.argv[2])
random.seed(seed)
if "numpy" in env["package_versions"]:
    import numpy
    numpy.random.seed(seed)
namespace = {"__name__": "__main__"}
count = 0
emit("ready", **env)
for line in requests:
    msg = json.loads(line)
    os.chdir(root)
    if msg["op"] == "inspect":
        emit("variables", variables=variables())
    elif msg["op"] == "execute":
        count += 1
        try:
            execute(msg["source"])
        except BaseException as error:
            emit("error", name=type(error).__name__, message=str(error),
                 traceback=traceback.format_exception(error))
        emit("done", execution_count=count)
