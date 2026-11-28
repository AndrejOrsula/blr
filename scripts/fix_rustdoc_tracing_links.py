#!/usr/bin/env python3
"""Repair inherited tracing links in the standalone Rustdoc export."""

import re
import sys
from html.parser import HTMLParser
from pathlib import Path

SUBSCRIBER_LINKS = {
    "super::Subscriber": "trait.Subscriber.html",
    "dispatcher#setting-the-default-subscriber": (
        "dispatcher/index.html#setting-the-default-subscriber"
    ),
}
METHODS = {
    "method.in_current_span": (
        "impl-Instrument-for-T",
        {
            "super::Span::current()": "struct.Span.html#method.current",
            "crate::Span": "struct.Span.html",
        },
    ),
    "method.with_subscriber": ("impl-WithSubscriber-for-T", SUBSCRIBER_LINKS),
    "method.with_current_subscriber": ("impl-WithSubscriber-for-T", SUBSCRIBER_LINKS),
}
IMPL_IDS = {impl for impl, _ in METHODS.values()}
HREF = re.compile(r"\shref\s*=\s*(['\"])(.*?)\1")


class LinkRepair(HTMLParser):
    def __init__(self, text: str, base_url: str) -> None:
        super().__init__()
        self.base_url = base_url
        self.line_starts = [0] + [i + 1 for i, char in enumerate(text) if char == "\n"]
        self.details: list[dict[str, str | None]] = []
        self.edits: list[tuple[int, int, str]] = []

    def _detail(self, class_name: str) -> dict[str, str | None] | None:
        return next(
            (
                frame
                for frame in reversed(self.details)
                if class_name in (frame["class"] or "").split()
            ),
            None,
        )

    def _section(self, attrs: dict[str, str | None]) -> None:
        item_id = attrs.get("id")
        classes = (attrs.get("class") or "").split()
        if item_id in IMPL_IDS:
            frame = self._detail("implementors-toggle")
            if frame is not None:
                frame["impl"] = item_id
        elif item_id in METHODS and "trait-impl" in classes:
            impl, _ = METHODS[item_id]
            if any(frame["impl"] == impl for frame in self.details):
                frame = self._detail("method-toggle")
                if frame is not None:
                    frame["method"] = item_id

    def _anchor(self, attrs: dict[str, str | None]) -> None:
        method = next(
            (frame["method"] for frame in reversed(self.details) if frame["method"]),
            None,
        )
        if method is None:
            return
        target = METHODS[method][1].get(attrs.get("href"))
        raw_href = HREF.search(self.get_starttag_text())
        if target is None or raw_href is None or raw_href.group(2) != attrs.get("href"):
            return
        line, column = self.getpos()
        start = self.line_starts[line - 1] + column + raw_href.start(2)
        self.edits.append(
            (start, start + len(raw_href.group(2)), self.base_url + target)
        )

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        values = dict(attrs)
        if tag == "details":
            self.details.append(
                {"class": values.get("class"), "impl": None, "method": None}
            )
        elif tag == "section":
            self._section(values)
        elif tag == "a":
            self._anchor(values)

    def handle_endtag(self, tag: str) -> None:
        if tag == "details" and self.details:
            self.details.pop()


def main() -> int:
    if len(sys.argv) != 5:
        print(
            "usage: fix_rustdoc_tracing_links.py DOC_ROOT TRACING_VERSION LEBE_VERSION NALGEBRA_VERSION",
            file=sys.stderr,
        )
        return 2
    root = Path(sys.argv[1])
    tracing_version, lebe_version, nalgebra_version = sys.argv[2:]
    base_url = f"https://docs.rs/tracing/{tracing_version}/tracing/"
    stale_dependency_hrefs = {
        "https://docs.rs/lebe/0.5.0/lebe/io/trait.ReadPrimitive.html#method.read_from_native_endian": (
            f"https://docs.rs/lebe/{lebe_version}/lebe/io/trait.ReadPrimitive.html#method.read_from_native_endian"
        ),
        "https://docs.rs/nalgebra/0.25.0/nalgebra/base/unit/struct.Unit.html#method.new_normalize": (
            f"https://docs.rs/nalgebra/{nalgebra_version}/nalgebra/base/struct.Unit.html#method.new_normalize"
        ),
    }
    repaired = 0
    for path in sorted((root / "blr").rglob("*.html")):
        with path.open(encoding="utf-8", newline="") as page:
            original = page.read()
        dependency_edits = []
        for match in HREF.finditer(original):
            replacement = stale_dependency_hrefs.get(match.group(2))
            if replacement is not None:
                dependency_edits.append((match.start(2), match.end(2), replacement))
        parser = LinkRepair(original, base_url)
        parser.feed(original)
        edits = parser.edits + dependency_edits
        for start, end, replacement in reversed(edits):
            original = original[:start] + replacement + original[end:]
        if edits:
            with path.open("w", encoding="utf-8", newline="") as page:
                page.write(original)
            repaired += len(edits)
    print(f"Repaired inherited rustdoc hrefs: {repaired}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
