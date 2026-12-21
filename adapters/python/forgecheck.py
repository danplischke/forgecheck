"""Link Python tests without changing their signatures or results."""


def verifies(*ids):
    if not ids or len(set(ids)) != len(ids):
        raise ValueError("expected distinct requirement IDs")

    def annotate(function):
        function.__forgecheck_ids__ = ids
        return function

    return annotate
