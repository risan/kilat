"""The store: class Fake is not here."""
from . import util
from .util import helper as h, LIMIT
from ..shop.sub.deep import Deep
import shop.sub.deep as deep
from dep import outside


class Store:
    size = 1

    def __init__(self, name):
        self.name = name

    def add(self, item, *rest, count=LIMIT):
        total = [item for item in rest]
        self.grow(total)
        return h(item) + util.helper(count) + self.size

    def grow(self, by):
        print(self.name, by)
        return deep.Deep(), Deep, outside


def main():
    store = Store("a")
    store.add(1)
    name = "outer"

    def inner(name):
        return name

    return inner(name)
