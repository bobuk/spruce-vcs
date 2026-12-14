"""Tools."""

import os
import sys


def one():
    return 11


def three():
    return sys.argv


class Box:
    def __init__(self):
        self.v = 0

    def get(self):
        return self.v

    def inc(self):
        self.v += 1
