import sys

from shop.receipt import receipt

print(receipt({name: int(count) for name, count in (arg.split("=") for arg in sys.argv[1:])}))
