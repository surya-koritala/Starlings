import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from require_native_signing import decide

MAC = {
    "APPLE_CERTIFICATE": "p12", "APPLE_CERTIFICATE_PASSWORD": "pw",
    "APPLE_SIGNING_IDENTITY": "Developer ID Application: Example (TEAM)", "APPLE_TEAM_ID": "TEAM",
}
WINDOWS = {"WINDOWS_CERTIFICATE": "pfx", "WINDOWS_CERTIFICATE_PASSWORD": "pw"}


class NativeSigningTests(unittest.TestCase):
    def test_complete_credentials_sign(self):
        self.assertEqual(decide("macOS", True, {**MAC, "APPLE_ID": "a", "APPLE_PASSWORD": "b"}), (True, []))
        api = {"APPLE_API_ISSUER": "i", "APPLE_API_KEY": "k", "APPLE_API_PRIVATE_KEY": "p8"}
        self.assertEqual(decide("macOS", False, {**MAC, **api}), (True, []))
        self.assertEqual(decide("Windows", True, WINDOWS), (True, []))

    def test_required_build_fails_without_secrets(self):
        sign, failures = decide("macOS", True, MAC)
        self.assertFalse(sign)
        self.assertIn("APPLE_ID+APPLE_PASSWORD or APPLE_API_ISSUER", failures[0])
        sign, failures = decide("Windows", True, {"WINDOWS_CERTIFICATE": " "})
        self.assertIn("WINDOWS_CERTIFICATE, WINDOWS_CERTIFICATE_PASSWORD", failures[0])

    def test_unrequired_build_stays_unsigned_but_partial_sets_fail(self):
        self.assertEqual(decide("Windows", False, {}), (False, []))
        self.assertEqual(decide("Linux", True, {}), (False, []))
        sign, failures = decide("Windows", False, {"WINDOWS_CERTIFICATE": "pfx"})
        self.assertEqual((sign, len(failures)), (False, 1))
        self.assertIn("incomplete", failures[0])


if __name__ == "__main__":
    unittest.main()
