"""Tools."""

import os
import sys
import json


def one():
    return 11


def three():
    return sys.argv


def four():
    return json.dumps({})


class Box:
    def __init__(self):
        self.v = 0

    def get(self):
        return self.v

    def inc(self):
        self.v += 1

    @property
    def empty(self):
        return self.v == 0
