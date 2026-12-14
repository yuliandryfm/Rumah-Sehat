"""Penjaga penerapan realm Keycloak (F1/F2/F3 review TD-204, TD-226; KEPUTUSAN-876, 878, 881-885; modul kritis T1,
ADR-011, ADR-032).

keycloak-config-cli 6.5.1 menerapkan atribut realm (termasuk `enabled`) lebih dulu, baru klien, aksi wajib, dan alur
(`RealmImportService.updateRealm`/`configureRealm`, `[SRC-1681]`). Alur puncak yang berubah dihapus, dibuat ulang, lalu
diisi eksekusi satu per satu menurut prioritas (urutan pembuatan yang diamati, `[SRC-1680]`). Subalur dan eksekusi di
dalam subalur dibuat DISABLED, lalu requirement-nya disetel dengan PUT terpisah (`[SRC-1681]`). Alur itu diikat lagi ke
realm di blok `finally`, juga saat impor gagal di tengah. Factory yang hilang atau galat sementara di langkah mana pun
dapat meninggalkan alur terikat sebagian (misalnya password saja).

Karena itu realm yang memakai provider rs-wa-* (`korporat`, `pasien` sejak CR-048 B48-T3, KEPUTUSAN-1344, dan `nakes`
sejak dibuat, B48-T4/EN-17) TERTUTUP
selama impor dan hanya dibuka oleh pasca-impor yang lulus (TD-226, KEPUTUSAN-881):
- `korporat.json`, `pasien.json`, dan `nakes.json` memuat `"enabled": false`;
- pra-impor menutup realm yang sudah ada sebelum keycloak-config-cli berjalan;
- pasca-impor satu-satunya langkah yang menyetel `enabled=true`, lalu membacanya kembali.
Realm `admin` (masih TOTP, TD-450) dibuka oleh berkas realm-nya sendiri (`enabled: true`, KEPUTUSAN-883), tetapi tetap
diperiksa dan ditutup bila berbeda.

Dua langkah wajib di setiap penerapan realm: lokal lewat scripts/keycloak-check.sh (satu-satunya jalur lokal,
KEPUTUSAN-887) dan skrip deploy production A32-T9/ADR-021 (TD-223). CI saat ini tidak mengimpor realm.

  pra-impor    Sebelum keycloak-config-cli.
               (1) Berkas realm yang dibuka pasca-impor wajib memuat `"enabled": false`.
               (2) Setiap `authenticator` dan `providerId` aksi wajib yang dirujuk berkas realm terdaftar di server
                   (Admin REST /admin/serverinfo).
               (3) Realm yang dibuka pasca-impor dan sudah ada ditutup (enabled=false, lalu dibaca kembali).
               GAGAL = keycloak-config-cli TIDAK dijalankan.
  pasca-impor  Sesudah keycloak-config-cli, JUGA bila keycloak-config-cli gagal. Untuk setiap realm di
               infra/keycloak/realms/*.json diperiksa:
               - alur terikat (browser, atur ulang, direct grant) sama persis dengan berkas (eksekusi, requirement,
                 urutan menurut prioritas, konfigurasi);
               - tidak ada klien dengan `authenticationFlowBindingOverrides`;
               - identity provider sama dengan berkas (di semua realm: tidak ada);
               - realm yang dibuka pasca-impor tiba dalam keadaan tertutup.
               Beda, tak terbaca, atau tiba terbuka = realm itu DITUTUP (enabled=false), realm lain tetap diperiksa,
               lalu GAGAL. Galat tak terduga di luar pemeriksaan per realm menutup semua realm yang belum diputuskan.
               Lulus = realm yang dibuka pasca-impor disetel enabled=true, lalu dibaca kembali.
  pasca-impor --impor-gagal
               Sama, tetapi tidak pernah membuka realm (dipakai bila keycloak-config-cli gagal atau proses terputus
               sebelum pasca-impor biasa selesai; F-2/F-4 review keamanan TD-226).

Realm yang ditutup dibuka lagi hanya oleh urutan pra-impor, keycloak-config-cli, dan pasca-impor yang lulus (prosedur:
infra/keycloak/README.md). Bila proses terputus di antara impor dan pasca-impor, realm `korporat`, `pasien`, dan `nakes` tetap tertutup
(gagal-tertutup). keycloak-check.sh menjalankan `pasca-impor --impor-gagal` di trap EXIT/INT/TERM bila pasca-impor
biasa belum selesai, dan mengunci urutan pra-impor sampai pasca-impor dengan flock; skrip deploy production wajib
memakai kunci dan trap yang sama (TD-223).

Lingkungan: KC_CHECK_BASE_URL, KC_CHECK_ADMIN_USER, KC_CHECK_ADMIN_PASSWORD. Tidak mencetak rahasia.
Pakai: python3 -I -B infra/keycloak/test/keycloak_deploy_guard.py pra-impor | pasca-impor [--impor-gagal]
Test unit (tanpa Docker): python3 -I -B infra/keycloak/test/test_keycloak_deploy_guard.py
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
# Realm aplikasi yang memakai kode WhatsApp (ADR-032; CR-048 B48-T3 menambah `pasien`, KEPUTUSAN-1344; B48-T4/EN-17
# menambah `nakes` sejak realm dibuat). `admin` belum beralih (TD-450). Sama dengan keycloak_check.REALM_WA dan provider
# WaRealm.SERVED.
REALM_WA = ("korporat", "pasien", "nakes")
# Realm yang tertutup selama impor dan hanya dibuka pasca-impor yang lulus (TD-226, KEPUTUSAN-881): semua realm kode
# WhatsApp. Realm lain dibuka oleh berkas realm-nya sendiri (KEPUTUSAN-883).
REALM_DIBUKA_PASCA = REALM_WA
ALUR_TERIKAT = ("browserFlow", "resetCredentialsFlow", "directGrantFlow")
# Factory autentikator provider rs-wa-otp (F1 a/e, KEPUTUSAN-878). Pra-impor memeriksa semua autentikator yang dirujuk
# realm, termasuk keempatnya, dan keycloak_check.cek_alur_wa memeriksa keempatnya termuat.
FACTORY_WA = ("rs-wa-gate", "rs-wa-otp-form", "rs-wa-account-guard", "rs-wa-default-2fa")


def nama_realm():
    """Nama realm dari berkas infra/keycloak/realms/*.json, urut nama berkas."""
    return [os.path.basename(p)[: -len(".json")] for p in sorted(glob.glob(os.path.join(DIR_REALM, "*.json")))]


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


def beda_klien_idp(get, realm, rj):
    """F3 review TD-204: tidak ada klien dengan override alur (melewati alur terikat), dan identity provider sama dengan
    berkas realm."""
    beda = []
    for c in get(f"{realm}/clients"):
        o = c.get("authenticationFlowBindingOverrides") or {}
        if o:
            beda.append(f"klien {c.get('clientId')!r} punya authenticationFlowBindingOverrides {sorted(o)}")
    harap = sorted(x.get("alias") for x in rj.get("identityProviders") or [])
    ada = sorted(x.get("alias") for x in get(f"{realm}/identity-provider/instances"))
    if ada != harap:
        beda.append(f"identity provider {ada}, berkas {harap}")
    return beda


class Admin:
    def __init__(self, base, user, password):
        self.base, self.user, self.password = base.rstrip("/"), user, password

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
    for nama in nama_realm():
        rj = realm_json(nama)
        for f in rj.get("authenticationFlows", []):
            for e in f.get("authenticationExecutions", []):
                if not e.get("authenticatorFlow") and e.get("authenticator"):
                    auth.add(e["authenticator"])
        for a in rj.get("requiredActions", []):
            if a.get("providerId"):
                aksi.add(a["providerId"])
    return auth, aksi


def setel_enabled(admin, realm, nilai):
    """PUT enabled lalu GET; True hanya bila Keycloak mengembalikan nilai yang diminta."""
    r = admin.call("PUT", f"realms/{realm}", {"realm": realm, "enabled": nilai})
    return r.status == 204 and admin.get_realm(realm).get("enabled") is nilai


def pra_impor(admin):
    terbuka = [n for n in REALM_DIBUKA_PASCA if realm_json(n).get("enabled") is not False]
    if terbuka:
        print(f"GAGAL pra-impor: berkas realm {terbuka} wajib memuat \"enabled\": false (realm hanya dibuka pasca-impor yang "
              "lulus, TD-226); keycloak-config-cli TIDAK dijalankan", file=sys.stderr)
        return 1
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
    for realm in REALM_DIBUKA_PASCA:
        r = admin.call("GET", f"realms/{realm}")
        if r.status == 404:
            print(f"pra-impor [{realm}]: realm belum ada; keycloak-config-cli membuatnya tertutup (enabled=false dari berkas)")
            continue
        if r.status != 200 or not setel_enabled(admin, realm, False):
            print(f"GAGAL pra-impor [{realm}]: realm tidak dapat ditutup sebelum impor (HTTP {r.status}); keycloak-config-cli "
                  "TIDAK dijalankan", file=sys.stderr)
            return 1
        print(f"pra-impor [{realm}]: realm ditutup (enabled=false) sampai pasca-impor lulus")
    return 0


def tutup_realm(admin, realm, alasan, langkah="pasca-impor"):
    try:
        tertutup = setel_enabled(admin, realm, False)
    except Exception:  # noqa: BLE001 (penutupan yang gagal dilaporkan, tidak disembunyikan)
        tertutup = False
    keadaan = "DITUTUP (enabled=false)"
    if not tertutup:
        try:
            ada = admin.call("GET", f"realms/{realm}").status != 404
        except Exception:  # noqa: BLE001
            ada = True
        keadaan = "GAGAL DITUTUP, tutup manual sekarang" if ada else "tidak ada (tidak ada yang ditutup)"
    print(f"GAGAL {langkah} [{realm}]: {alasan}", file=sys.stderr)
    print(f"{langkah} [{realm}]: realm {keadaan}; ikuti prosedur infra/keycloak/README.md (pra-impor, impor ulang, "
          "pasca-impor lulus, baru realm terbuka)", file=sys.stderr)
    return 1


def pasca_impor_realm(admin, realm, impor_gagal=False):
    """Satu realm. 0 = sama dengan berkas (dan dibuka bila termasuk realm yang dibuka pasca-impor, kecuali mode impor gagal);
    1 = gagal (realm ditutup bila ada). Setiap galat di realm ini menutup realm ini saja (F-1 review keamanan TD-226)."""
    dibuka_pasca = realm in REALM_DIBUKA_PASCA
    try:
        rj = realm_json(realm)
        r = admin.call("GET", f"realms/{realm}")
        if r.status == 404:
            print(f"GAGAL pasca-impor [{realm}]: realm tidak ada (impor gagal sebelum realm dibuat; tidak ada yang ditutup)", file=sys.stderr)
            return 1
        if r.status != 200:
            raise RuntimeError(f"GET realms/{realm} -> HTTP {r.status}")
        beda = []
        if dibuka_pasca and (r.json() or {}).get("enabled") is not False:
            beda.append("realm tiba TERBUKA sebelum pasca-impor (hanya pasca-impor yang boleh membukanya; berkas realm wajib "
                        "memuat \"enabled\": false dan pra-impor wajib dijalankan)")
        beda += beda_alur(admin.get_realm, realm, rj) + beda_klien_idp(admin.get_realm, realm, rj)
    except Exception as e:  # noqa: BLE001 (tidak terbaca = tidak terbukti utuh; tutup)
        beda = [f"realm tidak terbaca: {type(e).__name__}: {e}"]
    if beda:
        return tutup_realm(admin, realm, f"berbeda dari {realm}.json:\n" + "\n".join(beda)[:4000])
    if not dibuka_pasca:
        print(f"pasca-impor [{realm}]: alur terikat, klien, dan identity provider sama dengan {realm}.json")
        return 0
    if impor_gagal:
        # F-4: sesudah keycloak-config-cli gagal, realm tidak pernah dibuka walau pohonnya kebetulan sama.
        print(f"pasca-impor --impor-gagal [{realm}]: sama dengan {realm}.json tetapi impor gagal; realm TETAP TERTUTUP")
        return 0
    try:
        dibuka = setel_enabled(admin, realm, True)
    except Exception as e:  # noqa: BLE001
        return tutup_realm(admin, realm, f"pembukaan realm gagal: {type(e).__name__}: {e}")
    if not dibuka:
        return tutup_realm(admin, realm, "pembukaan realm tidak terbaca kembali sebagai enabled=true")
    print(f"pasca-impor [{realm}]: realm tiba tertutup; alur terikat, klien, dan identity provider sama dengan {realm}.json; "
          "realm DIBUKA (enabled=true, dibaca kembali)")
    return 0


def pasca_impor(admin, impor_gagal=False, selesai=None):
    """Semua realm berkas. `selesai` mengumpulkan realm yang sudah diputuskan (diperiksa lalu dibuka/dibiarkan, atau
    ditutup), agar main() dapat menutup sisanya bila terjadi galat tak terduga."""
    selesai = set() if selesai is None else selesai
    hasil = 0
    for realm in nama_realm():
        hasil |= pasca_impor_realm(admin, realm, impor_gagal)
        selesai.add(realm)
    return hasil


def main(argv):
    langkah = tuple(argv[1:])
    if langkah not in (("pra-impor",), ("pasca-impor",), ("pasca-impor", "--impor-gagal")):
        print("pakai: keycloak_deploy_guard.py pra-impor | pasca-impor [--impor-gagal]", file=sys.stderr)
        return 2
    env = {n: os.environ.get(n) for n in ("KC_CHECK_BASE_URL", "KC_CHECK_ADMIN_USER", "KC_CHECK_ADMIN_PASSWORD")}
    kosong = [n for n, v in env.items() if not v]
    if kosong:
        print(f"variabel lingkungan wajib tidak ada: {kosong}", file=sys.stderr)
        return 2
    admin = Admin(env["KC_CHECK_BASE_URL"], env["KC_CHECK_ADMIN_USER"], env["KC_CHECK_ADMIN_PASSWORD"])
    selesai = set()
    try:
        if langkah[0] == "pra-impor":
            return pra_impor(admin)
        return pasca_impor(admin, impor_gagal=len(langkah) == 2, selesai=selesai)
    except Exception as e:  # noqa: BLE001
        print(f"GAGAL {' '.join(langkah)}: {type(e).__name__}: {e}", file=sys.stderr)
        if langkah[0] == "pra-impor":
            # Pra-impor yang tidak selesai: impor tidak dijalankan; realm yang dibuka pasca-impor ditutup bila belum.
            for realm in REALM_DIBUKA_PASCA:
                tutup_realm(admin, realm, "pemeriksaan tidak selesai", langkah="pra-impor")
        else:
            # Pasca-impor yang tidak selesai: setiap realm berkas yang belum diputuskan ditutup (F-1 review TD-226).
            try:
                sisa = [n for n in nama_realm() if n not in selesai]
            except Exception:  # noqa: BLE001
                sisa = list(REALM_DIBUKA_PASCA)
            for realm in sisa:
                tutup_realm(admin, realm, "pemeriksaan tidak selesai")
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
