"""Test unit penjaga penerapan realm (S-1 review kode TD-204, TD-226; KEPUTUSAN-884). Hanya pustaka standar, tanpa Docker.

Admin REST Keycloak ditiru oleh `AdminTiruan`: keadaan realm (enabled, pohon alur, klien, identity provider) dibangun
dari berkas infra/keycloak/realms/*.json, lalu dirusak per test. Dijalankan scripts/keycloak-check.sh sebelum Docker:
  python3 -I -B infra/keycloak/test/test_keycloak_deploy_guard.py
"""

import contextlib
import copy
import io
import os
import sys
import unittest
import urllib.parse

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import keycloak_deploy_guard as g  # noqa: E402


class Resp:
    def __init__(self, status, data=None):
        self.status = status
        self._data = data

    def json(self):
        return self._data


class AdminTiruan:
    """Tiruan Admin REST secukupnya untuk penjaga. `rusak` memetakan (metode, path) ke status HTTP atau pengecualian."""

    def __init__(self, enabled=None):
        self.realm = {}
        self.config = {}
        for nama in g.nama_realm():
            rj = g.realm_json(nama)
            alur = {}
            for kunci in g.ALUR_TERIKAT:
                alur[rj[kunci]] = [self._eksekusi(nama, x) for x in g.pohon_json(rj, rj[kunci])]
            self.realm[nama] = {
                "enabled": True if enabled is None else enabled.get(nama, True),
                "ikatan": {kunci: rj[kunci] for kunci in g.ALUR_TERIKAT},
                "alur": alur,
                "klien": [{"clientId": c["clientId"]} for c in rj.get("clients", [])] + [{"clientId": "account", "authenticationFlowBindingOverrides": {}}],
                "idp": [],
            }
        self.panggilan = []
        self.rusak = {}
        self.provider = {"authenticator": None, "required-action": None}
        self.baca_enabled_palsu = None  # nilai `enabled` yang dikembalikan GET sesudah PUT (uji baca kembali)

    def _eksekusi(self, realm, simpul):
        level, nama, req, cfg = simpul
        e = {"level": level, "requirement": req}
        if nama.startswith("alur:"):
            e.update(authenticationFlow=True, displayName=nama[len("alur:"):])
        else:
            e.update(authenticationFlow=False, providerId=nama)
        if cfg:
            cid = f"cfg-{realm}-{len(self.config)}"
            self.config[(realm, cid)] = dict(cfg)
            e["authenticationConfig"] = cid
        return e

    def serverinfo(self):
        auth, aksi = g.dirujuk()
        a = sorted(auth) if self.provider["authenticator"] is None else self.provider["authenticator"]
        r = sorted(aksi) if self.provider["required-action"] is None else self.provider["required-action"]
        return {"providers": {"authenticator": {"providers": {x: {} for x in a}},
                              "required-action": {"providers": {x: {} for x in r}}}}

    def call(self, method, path, body=None):
        self.panggilan.append((method, path, copy.deepcopy(body)))
        for (m, p), akibat in self.rusak.items():
            if m == method and p == path:
                if isinstance(akibat, Exception):
                    raise akibat
                return Resp(akibat, {})
        if method == "GET" and path == "serverinfo":
            return Resp(200, self.serverinfo())
        bagian = path.split("/")
        if bagian[0] != "realms" or len(bagian) < 2:
            return Resp(404)
        nama = bagian[1]
        d = self.realm.get(nama)
        if d is None:
            return Resp(404)
        sisa = "/".join(bagian[2:])
        if sisa == "" and method == "PUT":
            d["enabled"] = body["enabled"]
            return Resp(204)
        if sisa == "" and method == "GET":
            rep = {"realm": nama, "enabled": d["enabled"], **d["ikatan"]}
            if self.baca_enabled_palsu is not None and any(m == "PUT" for m, _, _ in self.panggilan):
                rep["enabled"] = self.baca_enabled_palsu
            return Resp(200, rep)
        if sisa.startswith("authentication/flows/") and sisa.endswith("/executions"):
            alias = urllib.parse.unquote(sisa[len("authentication/flows/"):-len("/executions")])
            return Resp(200, copy.deepcopy(d["alur"].get(alias, [])))
        if sisa.startswith("authentication/config/"):
            return Resp(200, {"config": self.config[(nama, sisa[len("authentication/config/"):])]})
        if sisa == "clients":
            return Resp(200, copy.deepcopy(d["klien"]))
        if sisa == "identity-provider/instances":
            return Resp(200, copy.deepcopy(d["idp"]))
        return Resp(404)

    def get(self, path):
        r = self.call("GET", path)
        if r.status != 200:
            raise RuntimeError(f"GET {path} -> HTTP {r.status}")
        return r.json()

    def get_realm(self, path):
        return self.get("realms/" + path)

    def put_enabled(self, realm):
        return [b["enabled"] for m, p, b in self.panggilan if m == "PUT" and p == f"realms/{realm}"]


def jalankan(langkah, admin):
    """Jalankan main() lewat jalur CLI sungguhan (variabel lingkungan wajib), dengan Admin diganti tiruan."""
    keluar, galat = io.StringIO(), io.StringIO()
    env = {"KC_CHECK_BASE_URL": "http://127.0.0.1:9", "KC_CHECK_ADMIN_USER": "uji", "KC_CHECK_ADMIN_PASSWORD": "uji"}
    asli_admin, asli_env = g.Admin, {n: os.environ.get(n) for n in env}
    try:
        g.Admin = lambda *_: admin
        os.environ.update(env)
        with contextlib.redirect_stdout(keluar), contextlib.redirect_stderr(galat):
            kode = g.main(["keycloak_deploy_guard.py", *([langkah] if isinstance(langkah, str) else langkah)])
    finally:
        g.Admin = asli_admin
        for n, v in asli_env.items():
            if v is None:
                os.environ.pop(n, None)
            else:
                os.environ[n] = v
    return kode, keluar.getvalue() + galat.getvalue()


def tertutup(korporat_enabled=False, pasien_enabled=False, nakes_enabled=False):
    """Keadaan sesudah keycloak-config-cli: realm kode WhatsApp (korporat, pasien, nakes) tertutup (dari berkas), realm
    lain terbuka."""
    return AdminTiruan(enabled={"korporat": korporat_enabled, "pasien": pasien_enabled, "nakes": nakes_enabled})


class BerkasRealm(unittest.TestCase):
    def test_korporat_tertutup_di_berkas_realm_lain_terbuka(self):
        # F2: keycloak-config-cli menerapkan `enabled` dari berkas sebelum alur; realm kode WhatsApp harus tertutup selama
        # impor. CR-048 B48-T3 (KEPUTUSAN-1344): pasien ikut; admin tetap TOTP dan dibuka berkasnya (TD-450).
        self.assertIs(g.realm_json("korporat").get("enabled"), False)
        self.assertIs(g.realm_json("pasien").get("enabled"), False)
        # B48-T4 (EN-17): realm nakes memakai kode WhatsApp sejak dibuat, jadi ikut tertutup selama impor.
        self.assertIs(g.realm_json("nakes").get("enabled"), False)
        self.assertEqual(g.REALM_DIBUKA_PASCA, ("korporat", "pasien", "nakes"))
        self.assertNotIn("admin", g.REALM_DIBUKA_PASCA)
        for nama in g.nama_realm():
            if nama not in g.REALM_DIBUKA_PASCA:
                self.assertIs(g.realm_json(nama).get("enabled"), True, nama)

    def test_semua_berkas_realm_diperiksa(self):
        self.assertEqual(g.nama_realm(), ["admin", "korporat", "nakes", "pasien"])


class PraImpor(unittest.TestCase):
    def test_factory_kurang_gagal_tanpa_put(self):
        a = AdminTiruan()
        a.provider["authenticator"] = sorted(set(g.dirujuk()[0]) - {"rs-wa-default-2fa"})
        kode, log = jalankan("pra-impor", a)
        self.assertEqual(kode, 1)
        self.assertIn("rs-wa-default-2fa", log)
        self.assertEqual(a.put_enabled("korporat"), [])

    def test_aksi_wajib_kurang_gagal(self):
        a = AdminTiruan()
        a.provider["required-action"] = sorted(set(g.dirujuk()[1]) - {"rs-wa-enroll"})
        self.assertEqual(jalankan("pra-impor", a)[0], 1)

    def test_daftar_provider_kosong_gagal(self):
        a = AdminTiruan()
        a.provider["authenticator"] = []
        kode, log = jalankan("pra-impor", a)
        self.assertEqual(kode, 1)
        self.assertIn("TIDAK dijalankan", log)
        self.assertEqual(a.put_enabled("korporat"), [])

    def test_lulus_menutup_realm_korporat_yang_ada(self):
        a = AdminTiruan()
        kode, _ = jalankan("pra-impor", a)
        self.assertEqual(kode, 0)
        self.assertEqual(a.put_enabled("korporat"), [False])
        self.assertEqual(a.put_enabled("pasien"), [False])
        self.assertIs(a.realm["korporat"]["enabled"], False)
        self.assertIs(a.realm["pasien"]["enabled"], False)
        self.assertIs(a.realm["admin"]["enabled"], True)
        self.assertEqual(a.put_enabled("admin"), [])

    def test_realm_belum_ada_lulus_tanpa_put(self):
        a = AdminTiruan()
        del a.realm["korporat"]
        kode, _ = jalankan("pra-impor", a)
        self.assertEqual(kode, 0)
        self.assertEqual(a.put_enabled("korporat"), [])

    def test_penutupan_gagal_berarti_impor_tidak_dijalankan(self):
        a = AdminTiruan()
        a.rusak[("PUT", "realms/korporat")] = 500
        self.assertEqual(jalankan("pra-impor", a)[0], 1)

    def test_penutupan_tidak_terbaca_kembali_gagal(self):
        a = AdminTiruan()
        a.baca_enabled_palsu = True
        self.assertEqual(jalankan("pra-impor", a)[0], 1)

    def test_berkas_korporat_terbuka_ditolak_sebelum_memanggil_keycloak(self):
        for realm in ("korporat", "pasien", "nakes"):
            a = AdminTiruan()
            asli = g.realm_json
            try:
                g.realm_json = lambda n, r=realm: dict(asli(n), enabled=True) if n == r else asli(n)
                kode, log = jalankan("pra-impor", a)
            finally:
                g.realm_json = asli
            self.assertEqual(kode, 1, realm)
            self.assertIn('"enabled": false', log)
            self.assertIn(realm, log)
            self.assertEqual(a.panggilan, [], realm)

    def test_pengecualian_tetap_menutup(self):
        a = AdminTiruan()
        a.rusak[("GET", "serverinfo")] = RuntimeError("putus")
        kode, _ = jalankan("pra-impor", a)
        self.assertEqual(kode, 1)
        self.assertIs(a.realm["korporat"]["enabled"], False)


class PascaImpor(unittest.TestCase):
    def test_sama_membuka_korporat_saja_lalu_membaca_kembali(self):
        # Nama lama dipertahankan: kini realm kode WhatsApp (korporat dan pasien) yang dibuka; admin tidak disentuh.
        a = tertutup()
        kode, log = jalankan("pasca-impor", a)
        self.assertEqual(kode, 0, log)
        for realm in ("korporat", "pasien", "nakes"):
            self.assertEqual(a.put_enabled(realm), [True], realm)
            self.assertIs(a.realm[realm]["enabled"], True, realm)
            i_put = max(i for i, (m, p, _) in enumerate(a.panggilan) if m == "PUT" and p == f"realms/{realm}")
            self.assertIn(("GET", f"realms/{realm}", None), a.panggilan[i_put + 1:], f"pembukaan {realm} dibaca kembali")
        self.assertEqual(a.put_enabled("admin"), [])
        self.assertIn("DIBUKA", log)

    def test_pasien_pohon_beda_menutup_pasien_korporat_tetap_dibuka(self):
        # CR-048 B48-T3: subalur faktor kedua pasien masih DISABLED = password saja; pasien ditutup, korporat dibuka.
        a = tertutup()
        alur = a.realm["pasien"]["alur"]["rs-browser-mfa"]
        next(e for e in alur if e.get("displayName") == "rs-wa-second-factor")["requirement"] = "DISABLED"
        kode, log = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertEqual(a.put_enabled("pasien"), [False])
        self.assertIs(a.realm["pasien"]["enabled"], False)
        self.assertIs(a.realm["korporat"]["enabled"], True)
        self.assertIn("GAGAL pasca-impor [pasien]", log)

    def test_pasien_tiba_terbuka_ditutup(self):
        a = tertutup(pasien_enabled=True)
        kode, log = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertIs(a.realm["pasien"]["enabled"], False)
        self.assertIn("tiba TERBUKA", log)

    def test_pohon_beda_menutup_lalu_gagal(self):
        # F1: subalur pembungkus dibuat tetapi masih DISABLED (addExecutionFlow), PUT REQUIRED belum terjadi.
        a = tertutup()
        alur = a.realm["korporat"]["alur"]["rs-browser-mfa"]
        pembungkus = next(e for e in alur if e.get("displayName") == "rs-wa-second-factor")
        pembungkus["requirement"] = "DISABLED"
        kode, log = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertEqual(a.put_enabled("korporat"), [False])
        self.assertIs(a.realm["korporat"]["enabled"], False)
        self.assertIn("rs-wa-second-factor", log)

    def test_pohon_terpotong_menutup(self):
        a = tertutup()
        a.realm["korporat"]["alur"]["rs-reset-credentials-mfa"] = a.realm["korporat"]["alur"]["rs-reset-credentials-mfa"][:3]
        self.assertEqual(jalankan("pasca-impor", a)[0], 1)
        self.assertIs(a.realm["korporat"]["enabled"], False)

    def test_ikatan_alur_beda_menutup(self):
        a = tertutup()
        a.realm["korporat"]["ikatan"]["browserFlow"] = "browser"
        self.assertEqual(jalankan("pasca-impor", a)[0], 1)
        self.assertNotIn(True, a.put_enabled("korporat"))

    def test_realm_lain_beda_ditutup_korporat_tetap_diperiksa(self):
        # F3: semua realm di infra/keycloak/realms/*.json dibandingkan; yang berbeda ditutup.
        a = tertutup()
        a.realm["admin"]["alur"]["rs-browser-mfa"][-1]["requirement"] = "DISABLED"
        kode, _ = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertEqual(a.put_enabled("admin"), [False])
        self.assertIs(a.realm["admin"]["enabled"], False)
        self.assertIs(a.realm["pasien"]["enabled"], True)
        self.assertIs(a.realm["korporat"]["enabled"], True)

    def test_override_alur_klien_menutup(self):
        for realm in ("korporat", "pasien", "nakes"):
            a = tertutup()
            a.realm[realm]["klien"][0]["authenticationFlowBindingOverrides"] = {"browser": "x"}
            kode, log = jalankan("pasca-impor", a)
            self.assertEqual(kode, 1, realm)
            self.assertIs(a.realm[realm]["enabled"], False, realm)
            self.assertIn("authenticationFlowBindingOverrides", log)

    def test_identity_provider_menutup(self):
        a = tertutup()
        a.realm["korporat"]["idp"] = [{"alias": "google"}]
        kode, log = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertIs(a.realm["korporat"]["enabled"], False)
        self.assertIn("google", log)

    def test_korporat_tiba_terbuka_ditutup(self):
        # F2: realm yang tiba terbuka berarti ada yang membukanya selain pasca-impor (berkas atau pra-impor dilewati).
        a = tertutup(korporat_enabled=True)
        kode, log = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertIs(a.realm["korporat"]["enabled"], False)
        self.assertIn("tiba TERBUKA", log)

    def test_pengecualian_saat_membaca_alur_menutup(self):
        a = tertutup()
        a.rusak[("GET", "realms/korporat/authentication/flows/rs-browser-mfa/executions")] = RuntimeError("putus")
        kode, log = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertIs(a.realm["korporat"]["enabled"], False)
        self.assertNotIn(True, a.put_enabled("korporat"))
        self.assertIn("tidak terbaca", log)

    def test_pengecualian_get_awal_menutup_realm_itu_dan_lanjut(self):
        # F-1 review keamanan TD-226: galat di GET awal satu realm menutup realm itu saja; realm lain tetap diperiksa.
        for rusak, lain in (("admin", ("korporat", "pasien")), ("pasien", ("admin", "korporat"))):
            a = tertutup()
            a.rusak[("GET", f"realms/{rusak}")] = RuntimeError("putus")
            kode, log = jalankan("pasca-impor", a)
            self.assertEqual(kode, 1, rusak)
            self.assertIs(a.realm[rusak]["enabled"], False, rusak)
            self.assertIn(("GET", f"realms/{lain[1]}/clients", None), a.panggilan, f"{lain[1]} tetap diperiksa")
            self.assertIs(a.realm["korporat"]["enabled"], True, "korporat diperiksa dan dibuka")
            self.assertIn(f"GAGAL pasca-impor [{rusak}]", log)

    def test_status_get_awal_bukan_200_menutup(self):
        a = tertutup()
        a.rusak[("GET", "realms/pasien")] = 500
        self.assertEqual(jalankan("pasca-impor", a)[0], 1)
        self.assertEqual(a.put_enabled("pasien"), [False])

    def test_galat_tak_terduga_menutup_semua_realm_yang_belum_diputuskan(self):
        a = tertutup()
        asli = g.pasca_impor_realm

        def palsu(admin, realm, impor_gagal=False):
            if realm == "korporat":
                raise RuntimeError("galat penjaga")
            return asli(admin, realm, impor_gagal)
        try:
            g.pasca_impor_realm = palsu
            kode, _ = jalankan("pasca-impor", a)
        finally:
            g.pasca_impor_realm = asli
        self.assertEqual(kode, 1)
        self.assertEqual(a.put_enabled("admin"), [], "admin sudah diputuskan, tidak disentuh")
        self.assertEqual(a.put_enabled("korporat"), [False])
        self.assertEqual(a.put_enabled("pasien"), [False])

    def test_mutasi_pohon_lain_menutup(self):
        # Catatan test review keamanan TD-226: eksekusi hilang di tengah, dua eksekusi tertukar, nilai konfigurasi berubah.
        def hilang_tengah(a):
            alur = a.realm["korporat"]["alur"]["rs-browser-mfa"]
            del alur[len(alur) // 2]

        def tertukar(a):
            alur = a.realm["korporat"]["alur"]["rs-reset-credentials-mfa"]
            alur[0], alur[1] = alur[1], alur[0]

        def konfig_berubah(a):
            kunci = next(k_ for k_ in a.config if k_[0] == "korporat")
            nama = next(iter(a.config[kunci]))
            a.config[kunci][nama] = a.config[kunci][nama] + "x"

        for mutasi in (hilang_tengah, tertukar, konfig_berubah):
            a = tertutup()
            mutasi(a)
            kode, _ = jalankan("pasca-impor", a)
            self.assertEqual(kode, 1, mutasi.__name__)
            self.assertEqual(a.put_enabled("korporat"), [False], mutasi.__name__)


class PascaImporImporGagal(unittest.TestCase):
    """F-4 review keamanan TD-226: mode sesudah keycloak-config-cli gagal hanya memeriksa dan menutup."""

    def test_sama_tidak_pernah_membuka(self):
        a = tertutup()
        kode, log = jalankan(["pasca-impor", "--impor-gagal"], a)
        self.assertEqual(kode, 0)
        self.assertNotIn(True, a.put_enabled("korporat"))
        self.assertIs(a.realm["korporat"]["enabled"], False)
        self.assertIn("TETAP TERTUTUP", log)

    def test_beda_menutup(self):
        a = tertutup()
        a.realm["admin"]["alur"]["rs-browser-mfa"][-1]["requirement"] = "DISABLED"
        kode, _ = jalankan(["pasca-impor", "--impor-gagal"], a)
        self.assertEqual(kode, 1)
        self.assertIs(a.realm["admin"]["enabled"], False)

    def test_tiba_terbuka_ditutup(self):
        a = tertutup(korporat_enabled=True)
        self.assertEqual(jalankan(["pasca-impor", "--impor-gagal"], a)[0], 1)
        self.assertIs(a.realm["korporat"]["enabled"], False)

    def test_realm_tidak_ada_gagal_tanpa_put(self):
        a = tertutup()
        del a.realm["korporat"]
        kode, log = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertEqual(a.put_enabled("korporat"), [])
        self.assertIn("realm tidak ada", log)

    def test_pembukaan_tidak_terbaca_kembali_gagal_dan_ditutup(self):
        a = tertutup()
        a.baca_enabled_palsu = False
        kode, _ = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertEqual(a.put_enabled("korporat"), [True, False])

    def test_pembukaan_galat_tetap_tertutup(self):
        a = tertutup()
        a.rusak[("PUT", "realms/korporat")] = 500
        kode, _ = jalankan("pasca-impor", a)
        self.assertEqual(kode, 1)
        self.assertIs(a.realm["korporat"]["enabled"], False)


class Argumen(unittest.TestCase):
    def test_argumen_salah(self):
        self.assertEqual(jalankan("lain", AdminTiruan())[0], 2)
        self.assertEqual(jalankan(["pra-impor", "--impor-gagal"], AdminTiruan())[0], 2)
        self.assertEqual(jalankan(["pasca-impor", "--lain"], AdminTiruan())[0], 2)


if __name__ == "__main__":
    unittest.main(verbosity=1)
