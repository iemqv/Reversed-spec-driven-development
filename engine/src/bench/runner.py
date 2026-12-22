import json
import sys
import unittest

start, top, out = sys.argv[1:4]
sys.argv = ["python3 -m unittest"]
log = open(out, "w")


def write(**entry):
    log.write(json.dumps(entry) + "\n")
    log.flush()


class Result(unittest.TestResult):
    def record(self, test, status, detail=""):
        write(id=test.id(), status=status, detail=str(detail)[-2000:])

    def addSuccess(self, test):
        self.record(test, "ok")

    def addFailure(self, test, err):
        self.record(test, "failed", self._exc_info_to_string(err, test))

    def addError(self, test, err):
        self.record(test, "error", self._exc_info_to_string(err, test))

    def addSkip(self, test, reason):
        self.record(test, "skipped", reason)

    def addExpectedFailure(self, test, err):
        self.record(test, "ok")

    def addUnexpectedSuccess(self, test):
        self.record(test, "failed", "unexpected success")

    def addSubTest(self, test, subtest, err):
        if err is not None:
            self.record(test, "failed", self._exc_info_to_string(err, test))


suite = unittest.defaultTestLoader.discover(start, top_level_dir=top or None)
suite.run(Result())
write(done=True)
