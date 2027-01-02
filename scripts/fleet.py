#!/usr/bin/env python3
"""Local worktree coordination. Never starts a model or grants permissions."""
import argparse
import json
from dataclasses import dataclass
from pathlib import Path
import re
import subprocess
import sys


@dataclass
class Task:
    scope: Path
    status: str
    needs: list[str]


def header(path, content=None):
    lines = (path.read_text() if content is None else content).lstrip().splitlines()
    if lines and lines[0].startswith("# "):
        lines.pop(0)
    fields = {}
    for line in lines:
        if not fields and not line.strip():
            continue
        match = re.fullmatch(r"([A-Za-z][A-Za-z -]*):[ \t]*(.*)", line)
        if not match:
            break
        name, value = match.groups()
        if name in fields:
            raise ValueError(f"Duplicate {name} in {path}")
        fields[name] = value.strip()
    return fields


def load(base=None):
    tasks = {}
    if base is None:
        paths = sorted(Path(".scratch").glob("*/issues/*.md"))
    else:
        names = git("ls-tree", "-r", "--name-only", "-z", base, "--", ".scratch").split("\0")
        paths = [
            path for path in map(Path, names)
            if len(path.parts) == 4 and path.match(".scratch/*/issues/*.md")
        ]
    for path in paths:
        fields = header(path, None if base is None else git("show", f"{base}:{path.as_posix()}"))
        if "Scope" not in fields:
            continue
        scope = Path(fields["Scope"])
        if scope.is_absolute() or not scope.parts or ".." in scope.parts:
            raise ValueError(f"Invalid scope in {path}")
        key = path.stem
        if key in tasks or not re.fullmatch("[a-z0-9-]+", key):
            raise ValueError(f"Invalid or duplicate ticket {key}")
        tasks[key] = Task(scope, fields["Status"], fields.get("Blocked by", "").replace(",", " ").split())
    if not tasks:
        raise ValueError("No scoped tasks")
    return tasks


def check_dependencies(tasks, keys):
    for key in keys:
        if key not in tasks:
            raise ValueError(f"Unknown ticket {key}")
        for dep in tasks[key].needs:
            if dep not in tasks:
                raise ValueError(f"Unknown dependency {dep} for {key}")


def validate(tasks, selected, active=()):
    check_dependencies(tasks, selected)
    owners = list(active)
    for key in selected:
        task = tasks[key]
        if task.status != "ready-for-agent" or any(tasks[d].status != "verified" for d in task.needs):
            raise ValueError(f"Blocked ticket {key}")
        for scope in owners:
            if scope == task.scope or scope in task.scope.parents or task.scope in scope.parents:
                raise ValueError(f"Overlapping ownership for {key}")
        owners.append(task.scope)


def git(*args):
    return subprocess.check_output(["git", *args], text=True).rstrip("\n")


def assignment_path(worktree):
    return Path(git("-C", str(worktree), "rev-parse", "--absolute-git-dir")) / "fleet.json"


def assign(worktree, key, scope, base):
    with assignment_path(worktree).open("x") as record:
        json.dump({"ticket": key, "scope": str(scope), "base": base}, record)


def assignment(path, key=None):
    if not path.is_file():
        raise ValueError(f"Missing fleet assignment for {key}. Verify the original checkout before proceeding.")
    record = json.loads(path.read_text())
    if (key is not None and record["ticket"] != key) or not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", record["base"]):
        raise ValueError(f"Invalid assignment for {key}")
    scope = Path(record["scope"])
    if scope.is_absolute() or not scope.parts or ".." in scope.parts:
        raise ValueError(f"Invalid assigned scope for {key}")
    return scope, record["base"]


def active_scopes():
    for entry in git("worktree", "list", "--porcelain", "-z").split("\0\0"):
        if not entry:
            continue
        lines = entry.split("\0")
        path = assignment_path(lines[0].removeprefix("worktree "))
        prefix = "branch refs/heads/task/"
        key = next((line.removeprefix(prefix) for line in lines if line.startswith(prefix)), None)
        # A rebase may detach HEAD while the worktree still owns its assignment.
        if key is not None or path.exists():
            scope, _ = assignment(path, key)
            yield scope


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["plan", "start", "audit"])
    parser.add_argument("tickets", nargs="*")
    parser.add_argument("--base", help="Full reviewed commit at the current integration HEAD")
    args = parser.parse_args()
    if args.base is not None and args.action != "start":
        parser.error("--base applies only to start")
    if args.action == "plan":
        tasks = load()
        check_dependencies(tasks, tasks)
        for key, task in tasks.items():
            print(key, task.status, task.scope, "needs", *task.needs)
        return
    branch = git("branch", "--show-current")
    if args.action == "audit":
        if not branch.startswith("task/"):
            raise ValueError("Run audit inside a worker checkout")
        if git("rev-parse", "--show-prefix"):
            raise ValueError("Run audit at the worker root")
        scope, base = assignment(assignment_path("."), branch.removeprefix("task/"))
        paths = set()
        for revisions in ((base, "HEAD"), ("--cached", "HEAD"), ()):
            paths.update(git("diff", "--no-renames", "--name-only", "-z", *revisions, "--").split("\0"))
        paths.update(git("ls-files", "--others", "--exclude-standard", "-z").split("\0"))
        outside = sorted(p for p in paths if p and not Path(p).is_relative_to(scope))
        if outside:
            raise ValueError(f"Outside {scope}: {outside}")
        print("Scope OK", scope)
        return
    if not args.tickets or git("status", "--porcelain", "--untracked-files=all"):
        raise ValueError("Start from a clean checkout with explicit ticket IDs")
    base = git("rev-parse", "HEAD")
    if args.base is None:
        if branch != "main":
            raise ValueError("Start from clean, committed main or name the reviewed integration base")
    else:
        if args.base != base:
            raise ValueError("The full reviewed base must match HEAD")
        if not branch.startswith("integration/"):
            raise ValueError("--base requires the coordinator's integration branch")
        if subprocess.run(
            ["git", "merge-base", "--is-ancestor", "refs/heads/main", base], check=False
        ).returncode != 0:
            raise ValueError("The integration base must include current main")
    tasks = load(base)
    validate(tasks, args.tickets, active_scopes())
    for key in args.tickets:
        if Path(".worktrees", key).exists() or git("branch", "--list", f"task/{key}"):
            raise ValueError(f"Already exists: {key}")
    for key in args.tickets:
        path = Path(".worktrees", key)
        git("worktree", "add", "-b", f"task/{key}", str(path), base)
        assign(path, key, tasks[key].scope, base)
        print(f"{path}  {tasks[key].scope}  {base}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
