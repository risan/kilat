#!/usr/bin/env python3
"""Module docs.

More text.
"""
from __future__ import annotations
import os.path as p

MAX_SIZE = 10


@dataclass(frozen=True)
class Item(Base, metaclass=Meta):
    """An item."""

    name: str = "x"

    def __init__(self, name: str, *args, size: int = 3) -> None:
        self.name = f"{name!r:>{size}} {{literal}} {d['key']} \n"
        super().__init__()

    @property
    async def label(self) -> list[str]:
        raw = r"\d+"
        return [x for x in self.items if x is not None and x % 2 == 0]


def run(command):
    match command:
        case "go" | "stop":
            print(command, end="")
        case Point(x=0):
            pass
    match = re.match(r'x', command)
    type Alias = int
    text = '''multi
    line'''
    return lambda a: a @ b
if __name__ == "__main__":
    run(sys.argv[1])
