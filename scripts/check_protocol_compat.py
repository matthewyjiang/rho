#!/usr/bin/env python3
"""Check that rho-protocol only added to the last release's schema (#1657).

Since the last release, the protocol may add methods, notifications, error
codes, optional fields, and values of open enums: those with a variant marked
`x-rho-other`, which matches every value the enum does not list. Anything
else fails, because released clients and daemons rely on what they have:
removing, retyping, or constraining a field, making one required, adding a
required field to an existing object, or removing a value. Add a new field,
method or value instead, and keep the old one.

Who sends a value decides the rest. What the daemon sends (results,
notifications, error data) reaches clients that never asked for anything
new, so there a closed enum may gain no value, an object that refuses
unknown fields no field, and no field may become optional or nullable. In
the params a client sends, all of these pass: a client first reads in the
hello's answer what the daemon supports. The exceptions are `rho/hello`
itself and the methods of a refused connection, which a client calls
without that answer.

This holds at every major, 0 included. Only a higher major in
PROTOCOL_VERSION lifts it, and even then the handshake that a client and
daemon of different versions still exchange may only gain optional fields:
the version, role, capabilities and client `rho/hello` names, the data of
the error that refuses it, and the methods a person's frontend may still
make on a refused connection (`x-rho-refused-methods`).

At major 0 (#1776) a client and daemon need equal versions, so the version
stays put: another one would part every released client from newer daemons.
From major 1 on, any change needs a new minor, so a client can tell from
`rho/hello` what it may receive.

The baseline is the schema the last `rho-coding-agent` release shipped:
compatibility matters between released daemons and clients, not between
commits. So what no release has shipped yet may still change or go.
Descriptions and Rust names are not part of the contract, so changing them
needs nothing.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = Path("crates/rho-protocol/schema/protocol.json")
RELEASE_TAG = re.compile(r"rho-coding-agent-v(\d+)\.(\d+)\.(\d+)")
REMOTE = "origin"
OTHER = "x-rho-other"
# The root of the facts that say which methods a refused connection serves.
REFUSED = "refused connection"
# What a client and a daemon of different versions still read of each other:
# what a hello says of the client, which an older daemon reads to tell a
# person's frontend it may still update or restart it, and the refusal's
# data. The methods such a refused connection serves join these, as each
# schema lists them under `x-rho-refused-methods`.
HANDSHAKE = (
    ("method rho/hello params", ".protocol"),
    ("method rho/hello params", ".role"),
    ("method rho/hello params", ".capabilities"),
    ("method rho/hello params", ".client"),
    ("error -32001",),
    (REFUSED,),
)
REFUSED_METHODS = "x-rho-refused-methods"
# The members of a schema and of its methods, notifications and errors.
# Anything else fails the check: a new kind of message, such as a request
# from the daemon to a client, needs a decision here on who sends it.
DOCUMENT = {
    "$schema",
    "$defs",
    "title",
    "protocol",
    "methods",
    "notifications",
    "errors",
    REFUSED_METHODS,
}
MEMBERS = {
    "methods": {"params", "result"},
    "notifications": {"params"},
    "errors": {"name", "data"},
}
# Keys that describe a schema without constraining the wire.
ANNOTATIONS = {"description", "title", "default", "examples", "$comment", "deprecated"}
# Keys that narrow a type; any change to them is a change of the type.
CONSTRAINTS = {
    "format",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "pattern",
    "minItems",
    "maxItems",
    "uniqueItems",
}
# Every other key the walk understands. Any key outside these three sets
# fails the check, so a constraint the walk does not model is never ignored.
HANDLED = {
    "$ref",
    "allOf",
    "oneOf",
    "anyOf",
    "const",
    "enum",
    "type",
    "properties",
    "required",
    "items",
    "prefixItems",
    "additionalProperties",
    OTHER,
}

# Where a fact applies: a root such as `method rho/hello params`, then
# segments: `.field`, `[]` (items), `[0]` (a tuple's first value), `{}` (map values), ` <value>` (the variant
# with that tag), and ` required`.
Where = tuple[str, ...]


class Shape(NamedTuple):
    """A value of one or more JSON types."""

    kinds: frozenset[str]
    constraints: tuple[tuple[str, str], ...]
    # `additionalProperties: false`: unknown fields are refused.
    closed: bool
    nullable: bool


class Values(NamedTuple):
    """One of a set of values or tagged variants."""

    labels: frozenset[str]
    open: bool
    nullable: bool


class AnyValue(NamedTuple):
    """Any JSON value."""


class Required(NamedTuple):
    required: bool


class Exists(NamedTuple):
    """An error code that exists, or a method a refused connection serves."""


Fact = Shape | Values | AnyValue | Required | Exists


def facts(document: dict) -> dict[Where, Fact]:
    """Every wire constraint in `document`, keyed by where it applies, as
    clients see it: by method, notification, and field name, and errors by
    code, never by the Rust names in `$defs`."""
    unhandled = document.keys() - DOCUMENT
    for group, members in MEMBERS.items():
        for name, entry in document.get(group, {}).items():
            unhandled |= {f"{group} {name} {key}" for key in entry.keys() - members}
    if unhandled:
        raise ValueError(f"the check does not model {', '.join(sorted(unhandled))}")
    defs = document.get("$defs", {})
    out: dict[Where, Fact] = {}
    for name, method in document.get("methods", {}).items():
        walk(defs, method["params"], (f"method {name} params",), out)
        walk(defs, method["result"], (f"method {name} result",), out)
    for name, notification in document.get("notifications", {}).items():
        walk(defs, notification["params"], (f"notification {name} params",), out)
    for code, error in document.get("errors", {}).items():
        out[(f"error {code}",)] = Exists()
        if "data" in error:
            walk(defs, error["data"], (f"error {code}", " data"), out)
    for name in document.get(REFUSED_METHODS, []):
        out[(REFUSED, f" {name}")] = Exists()
    return out


def walk(
    defs: dict,
    node: object,
    path: Where,
    out: dict[Where, Fact],
    refs: frozenset[str] = frozenset(),
    nullable: bool = False,
) -> None:
    node, refs = resolve(defs, node, path, refs)
    if node is True or not node.keys() - ANNOTATIONS:
        out[path] = AnyValue()
        return
    unhandled = node.keys() - HANDLED - CONSTRAINTS - ANNOTATIONS
    if unhandled:
        raise ValueError(f"{render(path)}: the check does not model {', '.join(sorted(unhandled))}")
    # The walk reads one kind of value per node: variants, a set of values,
    # or a type. Narrowing beside variants or values would go unread.
    kind = node.keys() & {"oneOf", "anyOf", "const", "enum"}
    beside = node.keys() & (CONSTRAINTS | {"items", "additionalProperties"})
    if kind & {"const", "enum"}:
        beside |= node.keys() & {"properties", "required"}
    if len(kind) > 1 or (kind and beside):
        together = ", ".join(sorted(kind | beside))
        raise ValueError(f"{render(path)}: the check does not model {together} together")
    variants = node.get("oneOf", node.get("anyOf"))
    if variants is not None:
        resolved = [resolve(defs, variant, path, refs) for variant in variants]
        others = [(variant, inner) for variant, inner in resolved if variant != {"type": "null"}]
        nullable = nullable or len(others) < len(resolved)
        # `Option<T>` is `anyOf [T, null]`: the same wire as a nullable T.
        if len(others) == 1 and node.keys() <= {"oneOf", "anyOf"} | ANNOTATIONS:
            variant, inner = others[0]
            walk(defs, variant, path, out, inner, nullable)
            return
        labels: set[str] = set()
        open_ = False
        for index, (variant, inner) in enumerate(others):
            # Matches every value the others do not; what it matches grows
            # with them, so it has no facts of its own.
            if isinstance(variant, dict) and variant.get(OTHER):
                check_other(node, variant, path)
                open_ = True
                continue
            variant_values = variant_labels(variant, index)
            labels.update(variant_values)
            # A value is the whole of its variant; schemars groups values
            # without docs into one `enum`, so walking them would tie the
            # facts to how they are grouped.
            if isinstance(variant, dict) and ("const" in variant or "enum" in variant):
                continue
            for label in variant_values:
                walk(defs, variant, (*path, f" <{label}>"), out, inner)
        out[path] = Values(frozenset(labels), open_, nullable)
        # Fields beside the variants, as `#[serde(flatten)]` of an enum makes.
        walk_children(defs, node, path, out, refs)
        return
    if "const" in node:
        out[path] = Values(frozenset({json.dumps(node["const"])}), False, nullable)
        return
    if "enum" in node:
        labels = frozenset(json.dumps(value) for value in node["enum"] if value is not None)
        out[path] = Values(labels, False, nullable or None in node["enum"])
        return
    kinds = node.get("type", [])
    kinds = {kinds} if isinstance(kinds, str) else set(kinds)
    out[path] = Shape(
        kinds=frozenset(kinds - {"null"}),
        constraints=tuple(sorted((key, json.dumps(node[key])) for key in CONSTRAINTS & node.keys())),
        closed=node.get("additionalProperties") is False,
        nullable=nullable or "null" in kinds,
    )
    walk_children(defs, node, path, out, refs)


def walk_children(
    defs: dict, node: dict, path: Where, out: dict[Where, Fact], refs: frozenset[str]
) -> None:
    required = set(node.get("required", []))
    for name, field in node.get("properties", {}).items():
        out[(*path, f".{name}", " required")] = Required(name in required)
        walk(defs, field, (*path, f".{name}"), out, refs)
    if "items" in node:
        walk(defs, node["items"], (*path, "[]"), out, refs)
    # A tuple: each position is its own value.
    for index, item in enumerate(node.get("prefixItems", [])):
        walk(defs, item, (*path, f"[{index}]"), out, refs)
    if isinstance(node.get("additionalProperties"), dict):
        walk(defs, node["additionalProperties"], (*path, "{}"), out, refs)


def check_other(node: dict, variant: dict, path: Where) -> None:
    """Fails unless `variant` matches every value its enum does not list:
    any JSON value, any string, or any object with a string tag, beside the other variants
    under `anyOf` (under `oneOf`, a listed value would match twice)."""
    shape = {key: value for key, value in variant.items() if key not in ANNOTATIONS | {OTHER}}
    properties = shape.get("properties", {})
    any_string = shape == {"type": "string"}
    any_tag = (
        shape.keys() == {"type", "properties", "required"}
        and shape["type"] == "object"
        and list(properties.values()) == [{"type": "string"}]
        and shape["required"] == list(properties)
    )
    if "anyOf" not in node or (shape and not (any_string or any_tag)):
        raise ValueError(
            f"{render(path)}: its {OTHER} variant must be any value, any string or any tagged object, "
            "under anyOf"
        )


def resolve(
    defs: dict, node: object, path: Where, refs: frozenset[str]
) -> tuple[object, frozenset[str]]:
    """`node` with its `$ref` and `allOf` parts merged in, and the `$defs`
    names followed on the way to it, so a recursive type fails loudly."""
    if not isinstance(node, dict):
        return node, refs
    merged = {key: value for key, value in node.items() if key not in ("$ref", "allOf")}
    parts = list(node.get("allOf", []))
    if "$ref" in node:
        name = node["$ref"].removeprefix("#/$defs/")
        if name in refs:
            raise ValueError(f"{render(path)}: {name} contains itself; the check does not model recursion")
        refs = refs | {name}
        parts.insert(0, defs[name])
    for part in parts:
        part, refs = resolve(defs, part, path, refs)
        if part is True:
            continue
        properties = {**part.get("properties", {}), **merged.get("properties", {})}
        required = sorted({*part.get("required", []), *merged.get("required", [])})
        for key, value in part.items():
            if key in ("properties", "required") or key in ANNOTATIONS:
                merged.setdefault(key, value)
            elif merged.setdefault(key, value) != value:
                raise ValueError(f"{render(path)}: the check does not model two values of {key}")
        merged.pop("properties", None)
        merged.pop("required", None)
        if properties:
            merged["properties"] = properties
        if required:
            merged["required"] = required
    return merged, refs


def variant_labels(variant: object, index: int) -> list[str]:
    """How clients tell `variant` apart: its value, its tag, or, for an
    untagged union, its position."""
    if not isinstance(variant, dict):
        return [f"#{index}"]
    if "const" in variant:
        return [json.dumps(variant["const"])]
    if "enum" in variant:
        return [json.dumps(value) for value in variant["enum"]]
    required = set(variant.get("required", []))
    for name, field in variant.get("properties", {}).items():
        if name in required and isinstance(field, dict) and "const" in field:
            return [f"{name}={json.dumps(field['const'])}"]
    return [f"#{index}"]


def breaking_changes(
    baseline: dict[Where, Fact], current: dict[Where, Fact], may_widen: set[str]
) -> list[str]:
    """What `current` changed other than by adding. Under the roots in
    `may_widen`, accepting more than before counts as adding."""
    problems = []
    for path, old in baseline.items():
        new = current.get(path)
        if new is None:
            problems.append(f"{render(path)}: removed")
            continue
        if path[0] in may_widen:
            old = loosened(old, new)
        if old == new:
            continue
        if isinstance(old, Values) and isinstance(new, Values) and old._replace(labels=new.labels) == new:
            removed, added = old.labels - new.labels, new.labels - old.labels
            if removed:
                problems.append(f"{render(path)}: removed {', '.join(sorted(removed))}")
            if added and not old.open:
                problems.append(
                    f"{render(path)}: added {', '.join(sorted(added))} to a closed enum"
                )
        else:
            problems.append(f"{render(path)}: {describe(old)} became {describe(new)}")
    for path, new in current.items():
        if path in baseline:
            continue
        if path[-1] == "{}" and new != AnyValue():
            # The object took any other field before, unless it refused them.
            parent = baseline.get(path[:-1])
            if isinstance(parent, Shape) and not parent.closed:
                problems.append(f"{render(path)}: any value became {describe(new)}")
        if not isinstance(new, Required):
            continue
        # `path` is `(*parent, ".field", " required")`.
        parent = baseline.get(path[:-2])
        if parent is not None and new.required:
            problems.append(f"{render(path[:-1])}: added as required")
        elif isinstance(parent, Shape) and parent.closed and path[0] not in may_widen:
            problems.append(f"{render(path[:-1])}: added to an object that refuses unknown fields")
    return problems


def loosened(old: Fact, new: Fact) -> Fact:
    """`old`, widened wherever `new` is wider: optional, nullable, open to
    unknown fields or values, or with more values. Whatever still differs
    from `new` narrowed or changed type."""
    match old, new:
        case Required(), Required():
            return Required(old.required and new.required)
        case Shape(), Shape():
            return old._replace(
                closed=old.closed and new.closed, nullable=old.nullable or new.nullable
            )
        case Values(), Values():
            return Values(
                old.labels | new.labels, old.open or new.open, old.nullable or new.nullable
            )
    return old


def render(path: Where) -> str:
    return "".join(path)


def describe(fact: Fact) -> str:
    match fact:
        case Required(required):
            return "required" if required else "optional"
        case Shape(kinds, constraints, closed, nullable):
            details = [f"{key} {value}" for key, value in constraints]
            details += ["no unknown fields"] * closed + ["nullable"] * nullable
            text = "/".join(sorted(kinds)) or "untyped"
            return f"{text} ({', '.join(details)})" if details else text
        case Values(labels, open_, nullable):
            details = ["open"] * open_ + ["nullable"] * nullable
            text = "one of " + ", ".join(sorted(labels))
            return f"{text} ({', '.join(details)})" if details else text
        case AnyValue():
            return "any value"
        case Exists():
            return "present"


def version(document: dict) -> tuple[int, int]:
    protocol = document["protocol"]
    return protocol["major"], protocol["minor"]


def handshake(facts_: dict[Where, Fact], refused: frozenset[str]) -> dict[Where, Fact]:
    """The facts of `facts_` under [`HANDSHAKE`] and the `refused` methods."""
    prefixes = HANDSHAKE + tuple(
        (f"method {method} {part}",) for method in sorted(refused) for part in ("params", "result")
    )
    return {
        path: fact
        for path, fact in facts_.items()
        if any(path[: len(prefix)] == prefix for prefix in prefixes)
    }


def check(baseline: dict, current: dict, baseline_name: str) -> list[str]:
    """Why `current` may not ship after `baseline`; empty when it may."""
    before, after = facts(baseline), facts(current)
    old, new = version(baseline), version(current)
    if new < old:
        return [f"PROTOCOL_VERSION {new[0]}.{new[1]} is below {baseline_name}'s {old[0]}.{old[1]}"]
    # A method stays frozen once any version lists it.
    refused = frozenset(baseline.get(REFUSED_METHODS, []) + current.get(REFUSED_METHODS, []))
    # Every method is a client's request, and the daemon only answers and
    # notifies. A client that has read the hello's answer sends only what the
    # daemon reads, so params may widen, except where it calls without one.
    asked = baseline["methods"].keys() - refused - {"rho/hello"}
    may_widen = {f"method {name} params" for name in asked}
    if new[0] > old[0]:
        # Every version reads the handshake, across majors above all: that is
        # where a hello is refused.
        before, after = handshake(before, refused), handshake(after, refused)
        return [
            f"{problem} (clients and daemons of every version read the handshake, so it may "
            "only gain optional fields)"
            for problem in breaking_changes(before, after, may_widen)
        ]
    problems = [
        f"{problem} (the protocol may only add: keep what {baseline_name} has, and add a new "
        "optional field, method, or value of an open enum instead)"
        for problem in breaking_changes(before, after, may_widen)
    ]
    if new[0] == 0:
        if new != old:
            problems.append(
                f"PROTOCOL_VERSION rose from {old[0]}.{old[1]} to {new[0]}.{new[1]}; at major 0 a "
                "client and daemon need equal versions, so it stays put"
            )
    elif before != after and new == old:
        problems.append(
            f"the protocol changed since {baseline_name} but PROTOCOL_VERSION is still "
            f"{new[0]}.{new[1]}; raise the minor"
        )
    return problems


def latest_release(tags: list[str]) -> str | None:
    """The newest release among `tags`, by version rather than by text.
    Tags that are not `rho-coding-agent-vX.Y.Z` are not releases."""
    releases = {}
    for tag in tags:
        if match := RELEASE_TAG.fullmatch(tag):
            releases[tuple(map(int, match.groups()))] = tag
    return releases[max(releases)] if releases else None


def fetch_latest_release() -> str | None:
    """The newest release tag on the remote, fetched if it is not local.
    Asks the remote because local tags may be stale. Fetches shallowly only
    into a clone that is already shallow, such as CI's: a shallow fetch
    makes a full clone, and every worktree sharing it, shallow. A tagged
    commit already in the clone, such as the release commit CI checks out,
    only gets its tag: fetching it shallowly would make it a shallow boundary
    and cut the clone's history off there."""
    listing = git(
        "ls-remote",
        "--tags",
        REMOTE,
        "rho-coding-agent-v*",
        hint="offline, pass --baseline-ref with a local release tag",
    )
    # An annotated tag's peeled `<tag>^{}` line follows it and names its commit.
    commits = {}
    for line in listing.splitlines():
        commit, _, ref = line.partition("\t")
        commits[ref.removeprefix("refs/tags/").removesuffix("^{}")] = commit
    tag = latest_release(list(commits))
    if tag is None:
        return None
    if exists(f"{tag}^{{commit}}"):
        local = git("rev-parse", f"{tag}^{{commit}}").strip()
        if local != commits[tag]:
            raise SystemExit(f"error: local {tag} is {local}, but {REMOTE} has {commits[tag]}")
        return tag
    if exists(commits[tag]):
        git("tag", tag, commits[tag])
    else:
        shallow = git("rev-parse", "--is-shallow-repository").strip() == "true"
        depth = ["--depth=1"] if shallow else []
        git("fetch", "--no-tags", *depth, REMOTE, f"refs/tags/{tag}:refs/tags/{tag}")
    return tag


def exists(object_name: str) -> bool:
    return (
        subprocess.run(
            ["git", "cat-file", "-e", object_name], cwd=ROOT, capture_output=True
        ).returncode
        == 0
    )


def git(*arguments: str, hint: str | None = None) -> str:
    result = subprocess.run(["git", *arguments], cwd=ROOT, capture_output=True, text=True)
    if result.returncode != 0:
        message = f"error: git {' '.join(arguments)} failed: {result.stderr.strip()}"
        raise SystemExit(f"{message}\n{hint}" if hint else message)
    return result.stdout


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    baseline_source = parser.add_mutually_exclusive_group()
    baseline_source.add_argument("--baseline", type=Path, help="baseline schema file")
    baseline_source.add_argument(
        "--baseline-ref",
        help=f"git ref to read the baseline from (default: the newest release tag on {REMOTE})",
    )
    parser.add_argument("--current", type=Path, default=ROOT / SCHEMA, help="schema to check")
    arguments = parser.parse_args(argv)

    if arguments.baseline is not None:
        baseline_name = str(arguments.baseline)
        baseline_text = arguments.baseline.read_text()
    else:
        baseline_name = arguments.baseline_ref or fetch_latest_release()
        if baseline_name is None:
            print(f"{REMOTE} has no rho-coding-agent release tag; nothing to compare")
            return 0
        if not exists(f"{baseline_name}^{{commit}}"):
            print(f"error: {baseline_name} is not a commit", file=sys.stderr)
            return 1
        if not exists(f"{baseline_name}:{SCHEMA.as_posix()}"):
            # Passing here would let a moved schema skip the check.
            print(
                f"error: {baseline_name} has no {SCHEMA} to compare with. If the schema moved, read "
                f"the baseline from its old path; if {REMOTE} is a fork with old tags, push rho's "
                "newer release tags to it",
                file=sys.stderr,
            )
            return 1
        baseline_text = git("show", f"{baseline_name}:{SCHEMA.as_posix()}")

    baseline = json.loads(baseline_text)
    current = json.loads(arguments.current.read_text())
    problems = check(baseline, current, baseline_name)
    for problem in problems:
        print(f"error: {problem}", file=sys.stderr)
    if problems:
        return 1
    new = version(current)
    print(f"protocol {new[0]}.{new[1]} may follow {baseline_name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
