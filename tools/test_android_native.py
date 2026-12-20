"""离线检查 Android 绑定生成。运行 python -B tools/test_android_native.py。"""
from pathlib import Path
import runpy
import unittest
from unittest.mock import Mock, patch

native = runpy.run_path(str(Path(__file__).with_name("android-native.py")))
normalize = native["kotlin_unsigned_checksums"]


def fixture(items, unsigned=False):
    lines = [
        "internal object IntegrityCheckingUniffiLib {",
        "    init {",
        "        uniffiCheckContractApiVersion(this)",
        "        uniffiCheckApiChecksums(this)",
        "    }",
    ]
    for name, _ in items:
        lines += [f"    external fun uniffi_simple_live_ffi_checksum_{name}(", "    ): Short"]
    lines += ["}", "private fun uniffiCheckApiChecksums(lib: IntegrityCheckingUniffiLib) {"]
    for name, value in items:
        call = f"lib.uniffi_simple_live_ffi_checksum_{name}()"
        condition = f"({call}.toInt() and 0xffff) != {value}" if unsigned else f"{call} != {value}.toShort()"
        lines += [f"    if ({condition}) {{",
                  '        throw RuntimeException("UniFFI API checksum mismatch: test")', "    }"]
    lines += ["}", "fun other(value: Short) = value != 48617.toShort()", ""]
    return "\n".join(lines)


class KotlinChecksums(unittest.TestCase):
    def test_preserves_each_symbol_expected_value_and_failure_with_variable_api_count(self):
        items = [("func_bili_signed_in", 48617), ("func_zero", 0), ("method_test_low", 32767),
                 ("constructor_test_new", 32768), ("method_test_max", 65535)]
        for api in (items[:1], items, items + [(f"func_extra_{i}", i) for i in range(100)]):
            for newline in ("\n", "\r\n"):
                with self.subTest(size=len(api), newline=newline):
                    source = fixture(api).replace("\n", newline)
                    expected = fixture(api, unsigned=True).replace("\n", newline)
                    self.assertEqual(expected, normalize(source))

    def test_signed_and_zero_extended_returns_retain_exactly_the_same_16_bits(self):
        source = normalize(fixture([("func_bili_signed_in", 48617)]))
        self.assertIn("(lib.uniffi_simple_live_ffi_checksum_func_bili_signed_in().toInt() and 0xffff) != 48617",
                      source)
        for received in (-16919, 48617):
            self.assertEqual(48617, received & 0xffff)
            for bit in range(16):
                self.assertNotEqual(48617, (received ^ (1 << bit)) & 0xffff)

    def test_missing_duplicate_or_unrecognized_checks_do_not_partially_convert(self):
        item = ("func_first", 17)
        source = fixture([item, ("method_second", 48617)])
        for bad in (
            "", fixture([]), fixture([item, item]), source + source,
            source.replace("uniffiCheckApiChecksums(this)", "// uniffiCheckApiChecksums(this)"),
            source.replace("): Short", "): Int", 1),
            source.replace("method_second()", "func_first()"),
            source.replace("method_second()", "method_unexpected()"),
            source.replace("48617.toShort()", "65536.toShort()", 1),
            source.replace("48617.toShort()", "-1.toShort()", 1),
            source.replace("!= 48617", "== 48617", 1),
            source.replace("throw RuntimeException", "return //", 1),
            source.replace("    if (lib.", "    return\n    if (lib.", 1),
        ):
            with self.subTest(sample=bad), self.assertRaises(ValueError):
                normalize(bad)

    def test_generation_only_rewrites_kotlin_and_aborts_before_recording_incomplete_output(self):
        generate = native["bindings"]
        out = Path("synthetic")
        kotlin = out / "kotlin/uniffi/simple_live_ffi/simple_live_ffi.kt"
        items = [("func_test", 32768)]
        record = Mock()
        with (patch.dict(generate.__globals__, cargo=Mock(), source_snapshot=Mock(return_value={}),
                         write_build_info=record),
              patch("subprocess.run"), patch("subprocess.check_output", return_value=b"2"),
              patch.object(Path, "read_bytes", autospec=True, return_value=fixture(items).encode()) as read,
              patch.object(Path, "write_bytes", autospec=True) as write):
            generate(out, "swift")
            read.assert_not_called()
            write.assert_not_called()
            record.assert_not_called()
            generate(out, "kotlin")
            read.assert_called_once_with(kotlin)
            write.assert_called_once_with(kotlin, fixture(items, unsigned=True).encode())
            record.assert_called_once_with(out, {}, 2)
            read.return_value = b""
            with self.assertRaises(SystemExit):
                generate(out, "kotlin")
            self.assertEqual(1, write.call_count)
            self.assertEqual(1, record.call_count)


if __name__ == "__main__":
    unittest.main()
