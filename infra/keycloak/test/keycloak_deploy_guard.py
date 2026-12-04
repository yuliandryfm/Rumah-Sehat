"""Penjaga penerapan realm Keycloak (F1 review TD-204, KEPUTUSAN-876/878; modul kritis T1, ADR-011, ADR-032).

keycloak-config-cli 6.5.1 membuat ulang alur puncak yang berubah (hapus, buat, lalu tambah eksekusi satu per satu
menurut urutan larik) dan mengikat ulang alur itu ke realm di blok `finally`, juga saat impor gagal di tengah
(`AuthenticationFlowsImportService.recreateTopLevelFlow`, `resetFlowIfNeeded`). Factory autentikator yang tidak
terdaftar di image Keycloak membuat impor berhenti di eksekusi itu, sehingga alur terikat dapat tertinggal sebagian.

Dua langkah wajib di setiap penerapan realm (lokal, CI, dan skrip deploy production A32-T9/ADR-021, TD-223):

  pra-impor    Sebelum keycloak-config-cli. Setiap `authenticator` dan `providerId` aksi wajib yang dirujuk berkas
               realm harus terdaftar di server (Admin REST /admin/serverinfo). GAGAL = impor tidak dijalankan.
  pasca-impor  Sesudah keycloak-config-cli, juga bila keycloak-config-cli gagal. Alur terikat realm `korporat`
               (browser, atur ulang, direct grant) harus sama persis dengan korporat.json (eksekusi, requirement,
               urutan, konfigurasi). Bila tidak, realm `korporat` DITUTUP (enabled=false) supaya alur sebagian (mis.
               password saja) tidak pernah dipakai untuk login, lalu GAGAL. Realm dibuka lagi hanya oleh impor ulang
               yang berhasil diikuti pasca-impor yang lulus (prosedur: infra/keycloak/README.md).

Lingkungan: KC_CHECK_BASE_URL, KC_CHECK_ADMIN_USER, KC_CHECK_ADMIN_PASSWORD. Tidak mencetak rahasia.
Pakai: python3 -I -B infra/keycloak/test/keycloak_deploy_guard.py pra-impor|pasca-impor
"""

import difflib
import glob
import json
import os
import sys
import urllib.parse

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import kc_http as k  # noqa: E402

RAIZ = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
DIR_REALM = os.path.join(RAIZ, "infra", "keycloak", "realms")
REALM_WA = "korporat"
ALUR_TERIKAT = ("browserFlow", "resetCredentialsFlow", "directGrantFlow")
# Factory autentikator provider rs-wa-otp (F1 a/e, KEPUTUSAN-878); pra-impor memeriksa semua autentikator yang dirujuk realm,
# termasuk keempatnya, dan keycloak_check.cek_alur_wa memeriksa keempatnya termuat.
FACTORY_WA = ("rs-wa-gate", "rs-wa-otp-form", "rs-wa-account-guard", "rs-wa-default-2fa")


def realm_json(nama):
    with open(os.path.join(DIR_REALM, f"{nama}.json"), encoding="utf-8") as fh:
        return json.load(fh)


def pohon_json(rj, alias, level=0):
    """Pohon alur dari realm-as-code: (level, nama, requirement, konfigurasi) urut prioritas, depth-first."""
    f = next(x for x in rj["authenticationFlows"] if x["alias"] == alias)
    cfg = {c["alias"]: c["config"] for c in rj.get("authenticatorConfig", [])}
    hasil = []
    for e in sorted(f["authenticationExecutions"], key=lambda x: x["priority"]):
        nama = "alur:" + e["flowAlias"] if e["authenticatorFlow"] else e["authenticator"]
        hasil.append((level, nama, e["requirement"], cfg.get(e.get("authenticatorConfig"), {})))
        if e["authenticatorFlow"]:
            hasil += pohon_json(rj, e["flowAlias"], level + 1)
    return hasil


def pohon_live(get, realm, alias):
    """Pohon alur yang sama dari Admin REST (urutan respons Keycloak = urutan jalan, depth-first)."""
    hasil = []
    for e in get(f"{realm}/authentication/flows/{urllib.parse.quote(alias)}/executions"):
        nama = "alur:" + e.get("displayName", "?") if e.get("authenticationFlow") else e.get("providerId")
        cfg = {}
        if e.get("authenticationConfig"):
            cfg = get(f"{realm}/authentication/config/{e['authenticationConfig']}").get("config") or {}
        hasil.append((e.get("level", 0), nama, e.get("requirement"), cfg))
    return hasil


def beda_alur(get, realm, rj):
    """Daftar perbedaan alur terikat Keycloak hidup terhadap berkas realm (kosong = sama persis)."""
    d = get(realm)
    beda = []
    for kunci in ALUR_TERIKAT:
        alias = rj[kunci]
        if d.get(kunci) != alias:
            beda.append(f"{kunci} terikat ke {d.get(kunci)!r}, bukan {alias!r}")
            continue
        harap, ada = pohon_json(rj, alias), pohon_live(get, realm, alias)
        if harap != ada:
            diff = difflib.unified_diff([repr(x) for x in harap], [repr(x) for x in ada], "json", "Keycloak", lineterm="", n=0)
            beda.append(f"{kunci} ({alias}):\n" + "\n".join(list(diff)[:40]))
    return beda


class Admin:
    def __init__(self, base, user, password):
        self.base, self.user, self.password = base.rstrip("/"), user, password
        self._token = None

    def token(self):
        r = k.request("POST", self.base + "/realms/master/protocol/openid-connect/token",
                      form={"grant_type": "password", "client_id": "admin-cli", "username": self.user, "password": self.password})
        if r.status != 200:
            raise RuntimeError(f"login admin master gagal: HTTP {r.status}")
        return r.json()["access_token"]

    def call(self, method, path, body=None):
        return k.request(method, self.base + "/admin/" + path, data=body, headers={"Authorization": "Bearer " + self.token()})

    def get(self, path):
        r = self.call("GET", path)
        if r.status != 200:
            raise RuntimeError(f"GET {path} -> HTTP {r.status}")
        return r.json()

    def get_realm(self, path):
        return self.get("realms/" + path)


def dirujuk():
    """(autentikator, aksi wajib) yang dirujuk semua berkas realm."""
    auth, aksi = set(), set()
    for p in sorted(glob.glob(os.path.join(DIR_REALM, "*.json"))):
        with open(p, encoding="utf-8") as fh:
            rj = json.load(fh)
        for f in rj.get("authenticationFlows", []):
            for e in f.get("authenticationExecutions", []):
                if not e.get("authenticatorFlow") and e.get("authenticator"):
                    auth.add(e["authenticator"])
        for a in rj.get("requiredActions", []):
            if a.get("providerId"):
                aksi.add(a["providerId"])
    return auth, aksi


def pra_impor(admin):
    auth, aksi = dirujuk()
    info = admin.get("serverinfo").get("providers") or {}
    ada_auth = set(((info.get("authenticator") or {}).get("providers") or {}).keys())
    ada_aksi = set(((info.get("required-action") or {}).get("providers") or {}).keys())
    kurang = sorted(auth - ada_auth) + sorted(aksi - ada_aksi)
    if not ada_auth or kurang:
        print("GAGAL pra-impor: factory yang dirujuk realm tidak terdaftar di Keycloak; keycloak-config-cli TIDAK dijalankan "
              f"(impor akan berhenti di tengah dan dapat meninggalkan alur sebagian): {kurang or 'daftar provider kosong'}",
              file=sys.stderr)
        return 1
    print(f"pra-impor: {len(auth)} autentikator dan {len(aksi)} aksi wajib yang dirujuk realm terdaftar di Keycloak")
    return 0


def tutup_realm(admin, realm, alasan):
    r = admin.call("PUT", f"realms/{realm}", {"realm": realm, "enabled": False})
    tertutup = r.status == 204 and admin.get_realm(realm).get("enabled") is False
    print(f"GAGAL pasca-impor [{realm}]: {alasan}", file=sys.stderr)
    print(f"pasca-impor [{realm}]: realm {'DITUTUP (enabled=false)' if tertutup else 'GAGAL DITUTUP, tutup manual sekarang'}; "
          "ikuti prosedur infra/keycloak/README.md (impor ulang, pasca-impor lulus, baru realm terbuka)", file=sys.stderr)
    return 1


def pasca_impor(admin):
    rj = realm_json(REALM_WA)
    r = admin.call("GET", f"realms/{REALM_WA}")
    if r.status == 404:
        print(f"GAGAL pasca-impor [{REALM_WA}]: realm tidak ada (impor gagal sebelum realm dibuat; tidak ada yang ditutup)", file=sys.stderr)
        return 1
    try:
        beda = beda_alur(admin.get_realm, REALM_WA, rj)
    except Exception as e:  # noqa: BLE001 (alur tidak terbaca = tidak terbukti utuh; tutup)
        beda = [f"alur tidak terbaca: {type(e).__name__}: {e}"]
    if beda:
        return tutup_realm(admin, REALM_WA, "alur terikat berbeda dari korporat.json:\n" + "\n".join(beda)[:4000])
    print(f"pasca-impor [{REALM_WA}]: alur browser, atur ulang, dan direct grant sama persis dengan korporat.json")
    return 0


def main(argv):
    if len(argv) != 2 or argv[1] not in ("pra-impor", "pasca-impor"):
        print("pakai: keycloak_deploy_guard.py pra-impor|pasca-impor", file=sys.stderr)
        return 2
    env = {n: os.environ.get(n) for n in ("KC_CHECK_BASE_URL", "KC_CHECK_ADMIN_USER", "KC_CHECK_ADMIN_PASSWORD")}
    kosong = [n for n, v in env.items() if not v]
    if kosong:
        print(f"variabel lingkungan wajib tidak ada: {kosong}", file=sys.stderr)
        return 2
    admin = Admin(env["KC_CHECK_BASE_URL"], env["KC_CHECK_ADMIN_USER"], env["KC_CHECK_ADMIN_PASSWORD"])
    try:
        return pra_impor(admin) if argv[1] == "pra-impor" else pasca_impor(admin)
    except Exception as e:  # noqa: BLE001
        print(f"GAGAL {argv[1]}: {type(e).__name__}: {e}", file=sys.stderr)
        if argv[1] == "pasca-impor":
            try:
                return tutup_realm(admin, REALM_WA, "pemeriksaan tidak selesai")
            except Exception:  # noqa: BLE001
                pass
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
