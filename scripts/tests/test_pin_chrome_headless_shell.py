from __future__ import annotations

import io
import stat
import unittest
import zipfile

from scripts.pin_chrome_headless_shell import check_contents

EXECUTABLE = "chrome-headless-shell-linux64/chrome-headless-shell"


def archive(*entries: tuple[str, int]) -> zipfile.ZipFile:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as writer:
        for name, mode in entries:
            info = zipfile.ZipInfo(name)
            info.external_attr = mode << 16
            writer.writestr(info, b"")
    return zipfile.ZipFile(buffer)


class CheckContentsTests(unittest.TestCase):
    # Covers: the pin script refuses an archive rho-browser would refuse to
    # unpack (an entry that escapes the build, or a symlink) or could not
    # start (no executable), so a bad pin never lands.
    # Owner: chrome-headless-shell pin script

    def test_refuses_what_the_installer_cannot_use(self) -> None:
        regular = stat.S_IFREG | 0o755
        cases = (
            ("good", [(EXECUTABLE, regular), ("chrome-headless-shell-linux64/a/../b", regular)], True),
            ("escapes", [(EXECUTABLE, regular), ("../escaped", regular)], False),
            ("escapes deeper", [(EXECUTABLE, regular), ("a/../../escaped", regular)], False),
            ("absolute", [(EXECUTABLE, regular), ("/etc/escaped", regular)], False),
            ("drive", [(EXECUTABLE, regular), ("C:/escaped", regular)], False),
            ("symlink", [(EXECUTABLE, regular), ("chrome-headless-shell-linux64/link", stat.S_IFLNK | 0o777)], False),
            ("no executable", [("chrome-headless-shell-linux64/ABOUT", regular)], False),
        )
        for case, entries, accepted in cases:
            with self.subTest(case):
                if accepted:
                    check_contents(archive(*entries), "linux64")
                else:
                    with self.assertRaises(SystemExit):
                        check_contents(archive(*entries), "linux64")


if __name__ == "__main__":
    unittest.main()
