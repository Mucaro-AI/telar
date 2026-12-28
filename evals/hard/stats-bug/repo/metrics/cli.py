"""python3 -m metrics.cli export.csv"""
import sys

from .report import render, report_file

if __name__ == "__main__":
    print(render(report_file(sys.argv[1])))
