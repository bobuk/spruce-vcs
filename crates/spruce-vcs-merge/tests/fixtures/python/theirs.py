"""Tools."""

import os
import json


def one():
    return 1


def four():
    return json.dumps({})


class Box:
    def __init__(self):
        self.v = 0

    def get(self):
        return self.v

    @property
    def empty(self):
        return self.v == 0
