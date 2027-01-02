from __future__ import annotations

import contextlib
import copy
import io
import json
import subprocess
import tempfile
import unittest
from collections.abc import Callable
from pathlib import Path
from unittest import mock

from scripts import check_protocol_compat

COMMITTED = json.loads((check_protocol_compat.ROOT / check_protocol_compat.SCHEMA).read_text())
# A release of the committed schema at major 1, where an addition raises the
# minor. UNSTABLE is one at major 0, where the version stays put.
MAJOR, MINOR = 1, 0
RELEASED = {**COMMITTED, "protocol": {"major": MAJOR, "minor": MINOR}}
UNSTABLE = {**COMMITTED, "protocol": {"major": 0, "minor": 4}}


def changed(change: Callable[[dict], None], *, major: int = 0, minor: int = 1) -> dict:
    """The committed schema with `change` applied, its version raised by
    `major` and `minor`; a new major starts its minors at 0."""
    document = copy.deepcopy(RELEASED)
    change(document)
    document["protocol"] = (
        {"major": MAJOR + major, "minor": 0} if major else {"major": MAJOR, "minor": MINOR + minor}
    )
    return document


def unstable(change: Callable[[dict], None], *, major: int = 0, minor: int = 4) -> dict:
    """The committed schema with `change` applied, at major 0 unless raised."""
    return {**changed(change), "protocol": {"major": major, "minor": minor}}


def defs(document: dict) -> dict:
    return document["$defs"]


def add_optional_field(document: dict) -> None:
    defs(document)["SessionAttachParams"]["properties"]["follow"] = {"type": ["boolean", "null"]}


def add_required_field(document: dict) -> None:
    add_optional_field(document)
    defs(document)["SessionAttachParams"]["required"].append("follow")


def remove_param(document: dict) -> None:
    del defs(document)["SessionAttachParams"]["properties"]["after"]


def remove_param_value(document: dict) -> None:
    changes = defs(document)["SessionChange"]
    changes["oneOf"] = [
        variant
        for variant in changes["oneOf"]
        if variant["properties"]["kind"]["const"] != "permission_mode"
    ]


def add_param_variant(document: dict) -> None:
    defs(document)["SessionChange"]["oneOf"].append(
        {
            "type": "object",
            "properties": {"kind": {"const": "example"}, "value": {"type": "string"}},
            "required": ["kind", "value"],
        }
    )


def relax_param(document: dict) -> None:
    """A required param made optional and nullable."""
    steer = defs(document)["SessionSteerQuery"]
    steer["required"].remove("text")
    steer["properties"]["text"]["type"] = ["string", "null"]


def relax_result_field(document: dict) -> None:
    defs(document)["DaemonStatusAnswer"]["required"].remove("pid")


def allow_null_result(document: dict) -> None:
    defs(document)["DaemonStatusAnswer"]["properties"]["pid"]["type"] = ["integer", "null"]


def add_field_to_closed_params(document: dict) -> None:
    defs(document)["SessionExportBeginParams"]["properties"]["theme"] = {"type": ["string", "null"]}


def request_from_the_daemon(document: dict) -> None:
    document["client_methods"] = {"rho/client/ask": {"params": True, "result": True}}


def add_role(document: dict) -> None:
    defs(document)["ClientRole"]["oneOf"].append({"const": "robot", "type": "string"})


def require_optional_field(document: dict) -> None:
    defs(document)["SessionAttachParams"]["required"].append("after")


def retype_tuple_position(document: dict) -> None:
    defs(document)["DiffRow"]["properties"]["stats"]["prefixItems"][1]["type"] = "string"


def retype_field(document: dict) -> None:
    defs(document)["Seq"]["type"] = "string"


def remove_event_field(document: dict) -> None:
    for variant in defs(document)["SessionEvent"]["anyOf"]:
        variant["properties"].pop("text", None)
        if "text" in variant.get("required", []):
            variant["required"].remove("text")


def add_value(name: str) -> Callable[[dict], None]:
    def add(document: dict) -> None:
        enum = defs(document)[name]
        enum.get("oneOf", enum.get("anyOf")).insert(0, {"const": "paused", "type": "string"})

    return add


def close_enum(document: dict) -> None:
    enum = defs(document)["DetachReason"]
    enum["anyOf"] = [variant for variant in enum["anyOf"] if "x-rho-other" not in variant]


def remove_method(document: dict) -> None:
    del document["methods"]["rho/session/steer"]


def add_method(document: dict) -> None:
    document["methods"]["rho/session/example"] = copy.deepcopy(
        document["methods"]["rho/session/cancel"]
    )


def remove_error(document: dict) -> None:
    del document["errors"]["-32011"]


def require_restart_cost(document: dict) -> None:
    defs(document)["VersionRefusal"]["required"].append("restart")


def retype_version(document: dict) -> None:
    defs(document)["ProtocolVersion"]["properties"]["major"]["type"] = "string"


def rename_client_field(document: dict) -> None:
    client = defs(document)["ClientInfo"]
    client["properties"]["build"] = client["properties"].pop("version")
    client["required"] = ["build" if name == "version" else name for name in client["required"]]


def require_update_note(document: dict) -> None:
    result = defs(document)["DaemonUpdateResult"]
    result["properties"]["note"] = {"type": "string"}
    result["required"].append("note")


def allow_null_stream(document: dict) -> None:
    stream = defs(document)["HostStreamCloseParams"]["properties"]["stream"]
    stream["anyOf"] = [{"$ref": stream.pop("$ref")}, {"type": "null"}]


def stop_serving_refused(document: dict) -> None:
    document["x-rho-refused-methods"].remove("rho/daemon/restart")


def type_free_form_map(document: dict) -> None:
    arguments = defs(document)["SessionControlActParams"]["properties"]["arguments"]
    arguments["additionalProperties"] = {"type": "string"}


def refuse_unknown_fields(document: dict) -> None:
    defs(document)["HelloAnswer"]["additionalProperties"] = False


def cap_length(document: dict) -> None:
    defs(document)["SessionSteerQuery"]["properties"]["text"]["maxLength"] = 10


def reword(document: dict) -> None:
    defs(document)["SessionEvent"]["description"] = "Something that happened."


def rename_error(document: dict) -> None:
    document["errors"]["-32003"]["name"] = "SessionUnknown"


def inline_option(document: dict) -> None:
    """`Option<JobId>` written as a nullable string, as `Option<String>` is."""
    parent = defs(document)["JobSummary"]["properties"]["parent"]
    del parent["anyOf"]
    parent["type"] = ["string", "null"]


def reorder_option(document: dict) -> None:
    defs(document)["ToolCallUpdate"]["properties"]["kind"]["anyOf"].reverse()


def unmodelled_keyword(document: dict) -> None:
    defs(document)["SessionSteerQuery"]["properties"]["text"]["if"] = {"type": "string"}


def recursive_type(document: dict) -> None:
    defs(document)["Cursor"]["properties"]["next"] = {"$ref": "#/$defs/Cursor"}


def close_event(document: dict) -> None:
    defs(document)["SessionEvent"]["additionalProperties"] = False


def narrow_through_all_of(document: dict) -> None:
    defs(document)["Replay"]["allOf"] = [{"enum": ["tail"]}]


def cap_twice(document: dict) -> None:
    text = defs(document)["SessionSteerQuery"]["properties"]["text"]
    text["maxLength"] = 10
    text["allOf"] = [{"maxLength": 3}]


def add_setting_value(document: dict) -> None:
    defs(document)["ExtensionSettingValue"]["anyOf"].insert(-1, {"type": "number"})


def narrow_other(document: dict) -> None:
    """The open enum's catch-all back to the literal it replaces."""
    enum = defs(document)["DetachReason"]
    other = next(variant for variant in enum["anyOf"] if "x-rho-other" in variant)
    other["const"] = "unknown"


def other_under_one_of(document: dict) -> None:
    enum = defs(document)["JobKind"]
    enum["oneOf"] = enum.pop("anyOf")


def narrow_other_tag(document: dict) -> None:
    enum = defs(document)["ToolContent"]
    other = next(variant for variant in enum["anyOf"] if "x-rho-other" in variant)
    other["properties"]["type"]["const"] = "unknown"


class CompatibilityTests(unittest.TestCase):
    def check(self, current: dict) -> list[str]:
        baseline = UNSTABLE if current["protocol"]["major"] == 0 else RELEASED
        return check_protocol_compat.check(baseline, current, "the release")

    def test_additions_pass(self) -> None:
        for name, change in [
            ("an optional field", add_optional_field),
            ("a method", add_method),
            ("a value of an open enum", add_value("DetachReason")),
            ("an untagged extension setting value", add_setting_value),
            # A client sends these only to a daemon that knows them.
            ("a value of a closed enum in params", add_param_variant),
            ("a field of params that refuse unknown ones", add_field_to_closed_params),
            ("a param made optional and nullable", relax_param),
        ]:
            with self.subTest(name):
                self.assertEqual(self.check(changed(change)), [])
                self.assertEqual(self.check(unstable(change)), [])

    def test_anything_but_an_addition_needs_a_major(self) -> None:
        for name, change, expected in [
            (
                "a new required field",
                add_required_field,
                "method rho/session/attach params.follow: added as required",
            ),
            (
                "a field made required",
                require_optional_field,
                "method rho/session/attach params.after required: optional became required",
            ),
            ("a removed param", remove_param, "method rho/session/attach params.after: removed"),
            (
                "a value removed from params",
                remove_param_value,
                'method rho/session/configure params.change: removed kind="permission_mode"',
            ),
            (
                "a value only a newer client can name in its hello",
                add_role,
                'method rho/hello params.role: added "robot" to a closed enum',
            ),
            (
                "a result's field made optional",
                relax_result_field,
                "method rho/daemon/status result.pid required: required became optional",
            ),
            (
                "a result's field made nullable",
                allow_null_result,
                "method rho/daemon/status result.pid: "
                'integer (format "uint32", minimum 0) became '
                'integer (format "uint32", minimum 0, nullable)',
            ),
            (
                "a retyped field",
                retype_field,
                "notification rho/session/event params.seq: "
                'integer (format "uint64", minimum 0) became string (format "uint64", minimum 0)',
            ),
            (
                "a removed event field",
                remove_event_field,
                'notification rho/session/event params.event <type="notice">.text: removed',
            ),
            (
                "a value added to a closed enum",
                add_value("Replay"),
                'method rho/session/attach result.replay: added "paused" to a closed enum',
            ),
            (
                "an open enum closed",
                close_enum,
                "notification rho/session/detached params.reason: "
                'one of "daemon_stopping", "deleted", "lagged", "not_loaded", "restarting" (open) '
                'became one of "daemon_stopping", "deleted", "lagged", "not_loaded", "restarting"',
            ),
            (
                "a retyped tuple value",
                retype_tuple_position,
                'notification rho/session/event params.event <type="tool_call">.display <#0>.card'
                '.body <kind="diff">.lines[].stats[1]: '
                'integer (format "uint64", minimum 0) became string (format "uint64", minimum 0)',
            ),
            ("a removed method", remove_method, "method rho/session/steer params: removed"),
            (
                "a map of any values given a type",
                type_free_form_map,
                "method rho/session_control/act params.arguments{}: any value became string",
            ),
            ("a removed error code", remove_error, "error -32011: removed"),
            (
                "unknown fields refused",
                refuse_unknown_fields,
                "method rho/hello result: object became object (no unknown fields)",
            ),
            (
                "a constrained field",
                cap_length,
                "method rho/session/steer params.text: string became string (maxLength 10)",
            ),
        ]:
            with self.subTest(name):
                for current in [changed(change), unstable(change)]:
                    problems = [
                        problem.split(" (the protocol may")[0] for problem in self.check(current)
                    ]
                    self.assertIn(expected, problems)

    def test_a_new_major_may_change_what_the_handshake_does_not_carry(self) -> None:
        for change in [retype_field, remove_method, close_enum]:
            with self.subTest(change.__name__):
                for baseline, current in [
                    (RELEASED, changed(change, major=1)),
                    (UNSTABLE, unstable(change, major=1, minor=0)),
                ]:
                    problems = check_protocol_compat.check(baseline, current, "the release")
                    self.assertEqual(problems, [])

    def test_from_major_1_any_change_to_the_wire_needs_a_new_minor(self) -> None:
        self.assertEqual(
            self.check(changed(add_method, minor=0)),
            [
                "the protocol changed since the release but PROTOCOL_VERSION is still "
                f"{MAJOR}.{MINOR}; raise the minor"
            ],
        )

    def test_rewrites_that_keep_the_wire_change_nothing(self) -> None:
        for name, change in [
            ("a description", reword),
            ("an error's name", rename_error),
            ("an option written as a nullable type", inline_option),
            ("an option's variants reordered", reorder_option),
        ]:
            with self.subTest(name):
                self.assertEqual(self.check(changed(change, minor=0)), [])

    def test_schemas_the_check_cannot_judge_fail_loudly(self) -> None:
        for name, change, expected in [
            (
                "a kind of message whose sender it does not know",
                request_from_the_daemon,
                "the check does not model client_methods",
            ),
            (
                "an unmodelled keyword",
                unmodelled_keyword,
                "method rho/session/steer params.text: the check does not model if",
            ),
            (
                "a closed tagged enum",
                close_event,
                "method rho/session/history result.events[].event: the check does not model "
                "additionalProperties, anyOf together",
            ),
            (
                "an enum narrowed through allOf",
                narrow_through_all_of,
                "method rho/session/attach result.replay: the check does not model enum, oneOf together",
            ),
            (
                "a constraint given twice",
                cap_twice,
                "method rho/session/steer params.text: the check does not model two values of maxLength",
            ),
            (
                "an open enum's catch-all narrowed",
                narrow_other,
                "notification rho/session/detached params.reason: its x-rho-other variant must be "
                "any value, any string or any tagged object, under anyOf",
            ),
            (
                "an open enum under oneOf",
                other_under_one_of,
                'method rho/job/list result.jobs[].kind: its x-rho-other variant must be '
                "any value, any string or any tagged object, under anyOf",
            ),
            (
                "an open tagged enum's catch-all tag narrowed",
                narrow_other_tag,
                'method rho/session/history result.events[].event <type="tool_call">.content[]: its '
                "x-rho-other variant must be any value, any string or any tagged object, under anyOf",
            ),
            (
                "a recursive type",
                recursive_type,
                "method rho/session/attach params.after.next: Cursor contains itself; "
                "the check does not model recursion",
            ),
        ]:
            with self.subTest(name):
                with self.assertRaises(ValueError) as raised:
                    self.check(changed(change))
                self.assertEqual(str(raised.exception), expected)

    def test_a_field_added_to_a_closed_result_needs_a_major(self) -> None:
        closed = changed(refuse_unknown_fields, minor=0)
        with_field = copy.deepcopy(closed)
        defs(with_field)["HelloAnswer"]["properties"]["uptime"] = {"type": ["integer", "null"]}
        with_field["protocol"]["minor"] += 1
        [problem] = check_protocol_compat.check(closed, with_field, "the release")
        self.assertTrue(
            problem.startswith(
                "method rho/hello result.uptime: added to an object that refuses unknown fields"
            ),
            problem,
        )

    def test_the_version_never_goes_down(self) -> None:
        released = changed(lambda _: None, minor=3)
        self.assertEqual(
            check_protocol_compat.check(released, RELEASED, "the release"),
            [f"PROTOCOL_VERSION {MAJOR}.{MINOR} is below the release's {MAJOR}.{MINOR + 3}"],
        )


class VersionTests(unittest.TestCase):
    def test_at_major_0_only_a_higher_minor_removes(self) -> None:
        # Major 0 peers need equal versions, so a new minor parts them.
        released = unstable(add_method)
        for minor, may in [(3, False), (4, False), (5, True)]:
            with self.subTest(minor=minor):
                current = unstable(lambda _: None, minor=minor)
                problems = check_protocol_compat.check(released, current, "the release")
                self.assertEqual(not problems, may, problems)

    def test_a_new_version_may_only_add_optional_fields_to_the_handshake(self) -> None:
        # A hello is refused across majors, so that is where it must hold.
        for name, change, expected in [
            (
                "the refusal's data gains a required field",
                require_restart_cost,
                ["error -32001 data.restart required"],
            ),
            (
                "the version a hello names is retyped",
                retype_version,
                [
                    "error -32001 data.client.major",
                    "error -32001 data.daemon.major",
                    "method rho/hello params.protocol.major",
                ],
            ),
            (
                "the client a hello names changes",
                rename_client_field,
                [
                    "method rho/hello params.client.build",
                    "method rho/hello params.client.version",
                    "method rho/hello params.client.version required",
                ],
            ),
            (
                "a refused connection's method takes a null param",
                allow_null_stream,
                ["method rho/host/stream/close params.stream"],
            ),
            (
                "a refused connection stops serving a method",
                stop_serving_refused,
                ["refused connection rho/daemon/restart"],
            ),
            ("a hello names a new role", add_role, ["method rho/hello params.role"]),
            (
                "what a refused connection answers gains a required field",
                require_update_note,
                ["method rho/daemon/update/result result.note"],
            ),
        ]:
            with self.subTest(name):
                for major, minor in [(1, 0), (0, 5)]:
                    problems = check_protocol_compat.check(
                        UNSTABLE, unstable(change, major=major, minor=minor), "the release"
                    )
                    self.assertEqual(
                        sorted(problem.split(":")[0] for problem in problems), expected
                    )


class BaselineTests(unittest.TestCase):
    """What `main` compares with when given no baseline, as CI runs it."""

    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.git("init", "--quiet")
        self.git("remote", "add", "origin", str(self.root))
        self.schema = self.root / check_protocol_compat.SCHEMA
        self.schema.parent.mkdir(parents=True)

    def git(self, *arguments: str) -> None:
        identity = ["-c", "user.name=test", "-c", "user.email=test@example.com"]
        unsigned = ["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"]
        subprocess.run(["git", *identity, *unsigned, *arguments], cwd=self.root, check=True)

    def commit(self, change: Callable[[dict], None]) -> None:
        self.schema.write_text(json.dumps(unstable(change)))
        self.git("add", "--all")
        self.git("commit", "--quiet", "--allow-empty", "--message", "change")

    def run_check(self) -> int:
        with (
            mock.patch.object(check_protocol_compat, "ROOT", self.root),
            contextlib.redirect_stdout(io.StringIO()),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            return check_protocol_compat.main([])

    def test_only_what_the_last_release_shipped_is_held(self) -> None:
        self.commit(lambda _: None)
        self.git("tag", "rho-coding-agent-v3.30.0")
        self.commit(add_method)
        self.assertEqual(self.run_check(), 0)
        # Gone again before any release shipped it.
        self.commit(add_optional_field)
        self.assertEqual(self.run_check(), 0)
        self.git("tag", "rho-coding-agent-v3.31.0")
        self.commit(lambda _: None)
        self.assertEqual(self.run_check(), 1)

    def test_a_release_without_the_schema_fails(self) -> None:
        # As when the file moves: passing would skip the check unnoticed.
        self.git("commit", "--quiet", "--allow-empty", "--message", "release")
        self.git("tag", "rho-coding-agent-v3.30.0")
        self.commit(lambda _: None)
        self.assertEqual(self.run_check(), 1)


class LatestReleaseTests(unittest.TestCase):
    def test_picks_the_newest_version_not_the_last_in_text_order(self) -> None:
        tags = [
            "rho-coding-agent-v2.9.0",
            "rho-coding-agent-v2.33.1",
            "rho-coding-agent-v2.4.10",
            "rho-sdk-v6.0.0",
        ]
        self.assertEqual(check_protocol_compat.latest_release(tags), "rho-coding-agent-v2.33.1")
        tags += ["rho-coding-agent-v4.0.0-beta.2", "rho-coding-agent-v4.0.0-beta.10"]
        self.assertEqual(
            check_protocol_compat.latest_release(tags), "rho-coding-agent-v4.0.0-beta.10"
        )
        tags.append("rho-coding-agent-v4.0.0")
        self.assertEqual(check_protocol_compat.latest_release(tags), "rho-coding-agent-v4.0.0")
        self.assertIsNone(check_protocol_compat.latest_release(["rho-sdk-v6.0.0"]))


if __name__ == "__main__":
    unittest.main()
