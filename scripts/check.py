#!/usr/bin/env python3
"""Checks the specification, the code, and that the two agree.

Needs Python 3.11+, Node and Rust. Redocly is fetched by npx on first use.
"""

import copy
import json
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SPEC = ROOT / "spec"
CONTRACT = ROOT / "target" / "contract"
REDOCLY = "@redocly/cli@2"

FIXTURES = {
    "health": "Health",
    "new-capture": "NewItem",
    "new-capture-with-source": "NewItem",
    "saved": "SavedItem",
    "saved-again": "SavedItem",
    "search": "SearchPage",
    "approval-pending": "Approval",
    "error-key-reused": "Error",
    "error-token": "Error",
}

problems = []


def problem(text):
    problems.append(text)


def features():
    allowed = {
        "approach": {"rewrite", "replace", "new", "defer"},
        "phase": set("BCDEFGH-"),
        "status": {"todo", "partial", "done", "deferred"},
    }
    rows = tomllib.loads((SPEC / "features.toml").read_text())["feature"]
    seen = set()
    for row in rows:
        name = row.get("id", "?")
        if name in seen:
            problem(f"features.toml: {name} appears twice")
        seen.add(name)
        if not row.get("title"):
            problem(f"features.toml: {name} has no title")
        for key, values in allowed.items():
            if row.get(key) not in values:
                problem(f"features.toml: {name} has {key} {row.get(key)!r}")
        if len({row.get("approach") == "defer", row.get("phase") == "-",
                row.get("status") == "deferred"}) != 1:
            problem(f"features.toml: {name} is only partly deferred")
    return len(rows)


def links():
    count = 0
    for page in [ROOT / "README.md", *SPEC.glob("*.md")]:
        for target in re.findall(r"\]\(([^)#]+)[^)]*\)", page.read_text()):
            if "://" not in target:
                count += 1
                if not (page.parent / target).exists():
                    problem(f"{page.name}: no file {target}")
    return count


def load_api():
    """Lints the OpenAPI file, then reads it as JSON. Python has no YAML parser."""
    source = str(SPEC / "api-v1.yaml")
    with tempfile.TemporaryDirectory() as folder:
        out = Path(folder) / "api.json"
        for args in (["lint", source], ["bundle", source, "-o", str(out)]):
            run = subprocess.run(["npx", "--yes", REDOCLY, *args], cwd=ROOT,
                                 capture_output=True, text=True)
            if run.returncode:
                problem(f"redocly {args[0]}:\n{run.stdout}{run.stderr}")
                return None
        return json.loads(out.read_text())


def scopes(api):
    table = (SPEC / "architecture.md").read_text()
    known = set(re.findall(r"^\| `([a-z]+:[a-z]+)` \|", table, re.M))
    count = 0
    for path, item in api["paths"].items():
        for method, operation in item.items():
            if method == "parameters":
                continue
            count += 1
            scope = operation.get("x-scope")
            if scope is None and operation.get("security") != []:
                problem(f"{method} {path}: needs a token but names no scope")
            if scope is not None and scope not in known:
                problem(f"{method} {path}: unknown scope {scope}")
    return count


ANNOTATIONS = {"description", "default", "examples", "format", "title"}
TYPES = {
    "object": lambda v: isinstance(v, dict),
    "array": lambda v: isinstance(v, list),
    "string": lambda v: isinstance(v, str),
    "boolean": lambda v: isinstance(v, bool),
    "null": lambda v: v is None,
    "integer": lambda v: isinstance(v, int) and not isinstance(v, bool),
    "number": lambda v: isinstance(v, (int, float)) and not isinstance(v, bool),
}


def errors(value, schema, api, at="$"):
    """The part of JSON Schema that api-v1.yaml uses. An unknown keyword raises."""
    found = []
    for key, rule in schema.items():
        if key in ANNOTATIONS:
            continue
        bad = None
        if key == "$ref":
            target = api
            for part in rule.removeprefix("#/").split("/"):
                target = target[part]
            found += errors(value, target, api, at)
        elif key == "allOf":
            for part in rule:
                found += errors(value, part, api, at)
        elif key == "anyOf":
            bad = all(errors(value, part, api, at) for part in rule)
        elif key == "type":
            names = rule if isinstance(rule, list) else [rule]
            bad = not any(TYPES[name](value) for name in names)
        elif key == "const":
            bad = type(value) is not type(rule) or value != rule
        elif key == "enum":
            bad = value not in rule
        elif key == "required":
            if isinstance(value, dict):
                found += [f"{at}: {k} is missing" for k in rule if k not in value]
        elif key == "properties":
            if isinstance(value, dict):
                for name, part in rule.items():
                    if name in value:
                        found += errors(value[name], part, api, f"{at}.{name}")
        elif key == "additionalProperties" and rule is False:
            if isinstance(value, dict):
                extra = value.keys() - schema.get("properties", {}).keys()
                found += [f"{at}: {k} is not allowed" for k in sorted(extra)]
        elif key == "items":
            if isinstance(value, list):
                for i, part in enumerate(value):
                    found += errors(part, rule, api, f"{at}[{i}]")
        elif key == "pattern":
            bad = isinstance(value, str) and not re.search(rule, value)
        elif key in ("minLength", "maxLength", "minItems", "maxItems"):
            if isinstance(value, str if key.endswith("Length") else list):
                bad = len(value) < rule if key[:3] == "min" else len(value) > rule
        elif key in ("minimum", "maximum"):
            if TYPES["number"](value):
                bad = value < rule if key == "minimum" else value > rule
        else:
            raise SystemExit(f"check.py does not know the keyword {key!r} at {at}")
        if bad:
            found.append(f"{at}: {value!r} breaks {key} {rule!r}")
    return found


def fixtures(api):
    schemas = api["components"]["schemas"]
    on_disk = {p.stem for p in (SPEC / "fixtures").glob("*.json")}
    for name in sorted(on_disk ^ FIXTURES.keys()):
        problem(f"fixtures/{name}.json is not both on disk and listed in check.py")
    for name in sorted(on_disk & FIXTURES.keys()):
        value = json.loads((SPEC / "fixtures" / f"{name}.json").read_text())
        for text in errors(value, schemas[FIXTURES[name]], api):
            problem(f"fixtures/{name}.json {text}")

    # The checker itself must notice mistakes.
    good = json.loads((SPEC / "fixtures" / "new-capture.json").read_text())
    for path, value in [(("schema_version",), 2), (("kind",), "video"),
                        (("idempotency_key",), None), (("sha256",), "abc"),
                        (("source", "captured_at"), "2026-12-16T21:30:05"),
                        (("metadata", "tags"), [""])]:
        broken = copy.deepcopy(good)
        place = broken
        for part in path[:-1]:
            place = place[part]
        place[path[-1]] = value
        if not errors(broken, schemas["NewItem"], api):
            problem(f"check.py accepts a wrong {'.'.join(path)}")
    return len(on_disk)


def run(name, *command, folder=ROOT):
    done = subprocess.run(command, cwd=folder, capture_output=True, text=True)
    if done.returncode:
        problem(f"{name}:\n{(done.stdout + done.stderr)[-6000:]}")
    return done.returncode == 0


def code():
    shutil.rmtree(CONTRACT, ignore_errors=True)
    if not (ROOT / "web" / "node_modules").exists():
        run("npm ci", "npm", "ci", folder=ROOT / "web")
    return all([
        run("web", "npm", "run", "build", folder=ROOT / "web"),
        run("fmt", "cargo", "fmt", "--check"),
        run("clippy", "cargo", "clippy", "--all-targets", "--", "-D", "warnings"),
        run("test", "cargo", "test"),
    ])


def answers(api):
    """What the running service really answered in its tests, against the schemas."""
    files = sorted(CONTRACT.glob("*.json"))
    if len(files) < 15:
        problem(f"the tests left only {len(files)} answers in {CONTRACT}")
    for file in files:
        schema = api["components"]["schemas"][file.name.split(".")[0]]
        for text in errors(json.loads(file.read_text()), schema, api):
            problem(f"answer {file.name} {text}")
    return len(files)


def main():
    print(f"features  {features()}")
    print(f"links     {links()}")
    api = load_api()
    if api:
        print(f"routes    {scopes(api)}")
        print(f"fixtures  {fixtures(api)}")
    if code() and api:
        print(f"answers   {answers(api)}")
    for text in problems:
        print(f"PROBLEM   {text}", file=sys.stderr)
    print("failed" if problems else "ok")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
