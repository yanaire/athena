"""Entry point for Athena's bundled, hash-pinned Python workers."""
import ctypes
from importlib import import_module, metadata
import json
import os
from pathlib import Path
import platform
import resource
import runpy
import signal
import sys


def restrict_memory(cpu_seconds, memory_mib):
    def limit(kind, ceiling):
        soft, hard = resource.getrlimit(kind)
        ceiling = min(x for x in (soft, hard, ceiling) if x >= 0)
        resource.setrlimit(kind, (ceiling, ceiling))

    limit(resource.RLIMIT_CORE, 0)
    limit(resource.RLIMIT_FSIZE, 8 * 1024 * 1024)
    limit(resource.RLIMIT_CPU, cpu_seconds + 1)
    # RLIMIT_AS is supported on Linux. macOS still applies the CPU and file limits.
    if sys.platform == "linux":
        limit(resource.RLIMIT_AS, memory_mib * 1024 * 1024)


def linux_policy(parent_pid, environment_root):
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(1, signal.SIGKILL, 0, 0, 0) != 0 or os.getppid() != parent_pid:
        raise RuntimeError("parent lifetime binding unavailable")

    seccomp = ctypes.CDLL("libseccomp.so.2")
    seccomp.seccomp_init.argtypes = [ctypes.c_uint32]
    seccomp.seccomp_init.restype = ctypes.c_void_p
    seccomp.seccomp_syscall_resolve_name.argtypes = [ctypes.c_char_p]
    seccomp.seccomp_rule_add.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_int, ctypes.c_uint]
    seccomp.seccomp_rule_add_array.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_int,
                                               ctypes.c_uint, ctypes.c_void_p]
    seccomp.seccomp_load.argtypes = [ctypes.c_void_p]
    seccomp.seccomp_release.argtypes = [ctypes.c_void_p]
    context = seccomp.seccomp_init(0x7FFF0000)  # SCMP_ACT_ALLOW
    if not context:
        raise RuntimeError("seccomp context unavailable")
    try:
        for name in (
            "socket", "socketpair", "socketcall", "connect", "bind", "listen",
            "accept", "accept4", "execve", "execveat", "fork", "vfork",
            "setpgid", "setsid", "unshare", "setns", "ptrace",
            "io_uring_setup", "io_uring_enter", "io_uring_register",
        ):
            number = seccomp.seccomp_syscall_resolve_name(name.encode("ascii"))
            if number >= 0 and seccomp.seccomp_rule_add(context, 0x00050001, number, 0) != 0:
                raise RuntimeError("seccomp rule failed")

        class ArgumentCondition(ctypes.Structure):
            _fields_ = [("argument", ctypes.c_uint), ("operation", ctypes.c_int),
                        ("mask", ctypes.c_uint64), ("value", ctypes.c_uint64)]

        # Keep BLAS threads. Deny clone without CLONE_THREAD and let libc fall
        # back from clone3 to the inspectable clone interface.
        condition = ArgumentCondition(0, 7, 0x00010000, 0)
        clone = seccomp.seccomp_syscall_resolve_name(b"clone")
        clone3 = seccomp.seccomp_syscall_resolve_name(b"clone3")
        if clone < 0 or seccomp.seccomp_rule_add_array(context, 0x00050001, clone, 1, ctypes.byref(condition)) != 0:
            raise RuntimeError("seccomp clone rule failed")
        if clone3 >= 0 and seccomp.seccomp_rule_add(context, 0x00050026, clone3, 0) != 0:
            raise RuntimeError("seccomp clone3 rule failed")
        if seccomp.seccomp_load(context) != 0:
            raise RuntimeError("seccomp filter failed")
    finally:
        seccomp.seccomp_release(context)
    return use_landlock(libc, environment_root)


def use_landlock(libc, environment_root):
    # The Linux UAPI uses the same syscall numbers on the supported x86_64/aarch64 hosts.
    # Containers and older kernels can omit Landlock altogether.
    syscall = libc.syscall
    syscall.restype = ctypes.c_long
    abi = syscall(444, 0, 0, 1)
    if abi < 3:
        return "linux_seccomp"

    class PathBeneath(ctypes.Structure):
        _pack_ = 1
        _fields_ = [("access", ctypes.c_uint64), ("parent_fd", ctypes.c_int32)]

    read_file, read_dir = 1 << 2, 1 << 3
    execute = 1
    handled = ctypes.c_uint64((1 << 15) - 1)
    ruleset = syscall(444, ctypes.byref(handled), ctypes.sizeof(handled), 0)
    if ruleset < 0:
        raise RuntimeError("Landlock ruleset unavailable")

    def permit(path, rights):
        if not Path(path).exists():
            return
        path_fd = os.open(path, os.O_PATH | os.O_CLOEXEC)
        try:
            rule = PathBeneath(rights, path_fd)
            if syscall(445, ruleset, 1, ctypes.byref(rule), 0) != 0:
                raise RuntimeError("Landlock path rule failed")
        finally:
            os.close(path_fd)

    try:
        for path in {environment_root, sys.base_prefix, "/usr/lib", "/lib", "/lib64",
                     "/usr/share/fonts", "/usr/share/fontconfig", "/etc/fonts"}:
            permit(path, execute | read_file | read_dir)
        for path in {"/etc/localtime", "/etc/ld.so.cache", "/dev/urandom", "/proc/cpuinfo",
                     "/proc/meminfo", "/proc/stat"}:
            permit(path, read_file)
        permit(Path.cwd(), handled.value & ~execute)
        if libc.prctl(38, 1, 0, 0, 0) != 0 or syscall(446, ruleset, 0) != 0:
            raise RuntimeError("Landlock application failed")
    finally:
        os.close(ruleset)
    return "linux_seccomp_landlock"


def environment(policy):
    if platform.python_implementation() != "CPython" or sys.version_info[:2] != (3, 12):
        raise RuntimeError("expected CPython 3.12")
    return {
        "python": platform.python_version(),
        "architecture": platform.machine(),
        "policy": policy,
        "packages": {d.metadata["Name"].lower(): d.version for d in metadata.distributions()},
    }


def main():
    # Only Rust constructs these arguments and stages these script files.
    environment_root, mode, parent, seconds, memory, *modules = sys.argv[1:]
    restrict_memory(int(seconds), int(memory))
    policy = linux_policy(int(parent), environment_root) if sys.platform == "linux" else "macos_sandbox_exec"
    sys.path.append(str(Path(environment_root) / "lib/python3.12/site-packages"))
    if mode == "probe":
        for module in modules:
            import_module(module)
        response = {"environment": environment(policy)}
    else:
        request = json.loads(Path("request.json").read_bytes())
        recipe = runpy.run_path("recipe.py")["execute"]
        data, checks = recipe(request["tool"], request["parameters"])
        response = {"environment": environment(policy), "data": data, "checks": checks}
    print("ATHENA_RESULT " + json.dumps(response, ensure_ascii=True, allow_nan=False, separators=(",", ":")))


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        # Exception messages can contain file paths or data. Keep them out of receipts.
        print(type(error).__name__, file=sys.stderr)
        sys.exit(1)
