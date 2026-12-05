"""Shared sticky interruption guard; importing performs no effects."""


class Interruption:
    """One original non-Exception event, rethrown before every later callback."""
    def __init__(self):
        self.original = None

    def check(self):
        if self.original is not None:
            raise self.original

    def call(self, function, *args, **kwargs):
        self.check()
        try:
            result = function(*args, **kwargs)
        except BaseException as exc:
            if not isinstance(exc, Exception) and self.original is None:
                self.original = exc
            self.check()
            raise
        self.check()
        return result

    def wrap(self, function):
        return lambda *args, **kwargs: self.call(function, *args, **kwargs)
