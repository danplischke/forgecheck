"""Discover without importing. Execute a single test under unittest."""
import ast
import importlib.util
import inspect
import pathlib
import sys
import unittest

def trivial(statement):
    if isinstance(statement, ast.Pass):
        return True
    if isinstance(statement, ast.Expr):
        return isinstance(statement.value, ast.Constant)
    if isinstance(statement, ast.Assert):
        return all(isinstance(part, (ast.Constant, ast.Compare, ast.cmpop))
                   for part in ast.walk(statement.test))
    return False


path = pathlib.Path(sys.argv[1]).resolve()
if len(sys.argv) == 2:
    tree = ast.parse(path.read_bytes(), str(path))
    for owner in [tree, *(n for n in tree.body if isinstance(n, ast.ClassDef))]:
        for node in owner.body:
            if not isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
                continue
            for decorator in node.decorator_list:
                if not isinstance(decorator, ast.Call) or ast.unparse(decorator.func) != "forgecheck.verifies":
                    continue
                if not node.name.startswith("test") or not decorator.args or decorator.keywords:
                    raise ValueError(f"{path}:{node.lineno}: expected a test with requirement IDs")
                name = node.name if owner is tree else f"{owner.name}.{node.name}"
                for arg in decorator.args:
                    if not isinstance(arg, ast.Constant) or not isinstance(arg.value, str) or not arg.value.isascii() or not arg.value.isprintable():
                        raise ValueError("expected literal requirement IDs")
                    print(arg.value, node.lineno, name, int(all(map(trivial, node.body))), sep="\t")
else:
    # Optimized interpreters remove assert statements before execution.
    if sys.flags.optimize:
        print("Python optimization disables assertions", file=sys.stderr)
        sys.exit(77)
    sys.path[:0] = [str(path.parent), str(pathlib.Path.cwd())]
    spec = importlib.util.spec_from_file_location("_forgecheck_test", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    # Execute the source we inspected, avoiding timestamp-based bytecode reuse.
    source = path.read_bytes()
    exec(compile(source, str(path), "exec"), module.__dict__)
    owner, _, name = sys.argv[2].rpartition(".")
    if owner:
        case = getattr(module, owner)(name)
        if not isinstance(case, unittest.TestCase):
            raise TypeError("expected a unittest.TestCase")
        if inspect.iscoroutinefunction(getattr(case, name)) and not isinstance(case, unittest.IsolatedAsyncioTestCase):
            raise TypeError("async methods require IsolatedAsyncioTestCase")
    else:
        function = getattr(module, name)
        if inspect.iscoroutinefunction(function) or inspect.isgeneratorfunction(function):
            raise TypeError("use a synchronous test or IsolatedAsyncioTestCase")
        case = unittest.FunctionTestCase(function)
    function = getattr(case, name) if owner else function
    code = getattr(function, "__code__", None)
    node = next((n for n in ast.walk(ast.parse(source, str(path)))
                 if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))
                 and n.lineno == int(sys.argv[3]) and n.name == name), None)
    if (node is None or not node.decorator_list or code is None
            or code.co_filename != str(path)
            or code.co_firstlineno != node.decorator_list[0].lineno
            or not getattr(function, "__forgecheck_ids__", None)
            or inspect.isgeneratorfunction(function) or inspect.isasyncgenfunction(function)):
        sys.exit(77)
    result = unittest.TextTestRunner().run(unittest.TestSuite([case]))
    if result.skipped or result.expectedFailures or result.testsRun != 1:
        sys.exit(77)
    if not result.wasSuccessful():
        sys.exit(1)
    print("forgecheck: completed", name, file=sys.stderr)
