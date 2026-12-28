"""Test realm `pasien`, `admin`, dan `korporat` sebagai kode (korporat: F1-T85, F1-T87, F1-T88) terhadap Keycloak sungguhan (F1-T31, modul kritis T1).

Dijalankan oleh scripts/keycloak-check.sh setelah konfigurasi diterapkan dengan keycloak-config-cli.
Hanya pustaka standar Python 3. Semua user uji sintetis (domain .invalid) dan dihapus di akhir.

Dua kelompok pemeriksaan:
- konfigurasi lewat Admin REST (nilai realm, alur, required action, klien, profil user);
- perilaku lewat OIDC/halaman login: MFA wajib, kode pemulihan wajib, penguncian 5 gagal, pesan seragam,
  pendaftaran mati, PKCE wajib, rotasi token penyegar, Argon2, kebijakan password, atur ulang password
  tidak melewati OTP (US-103 AC4e), grant password ditolak.
- klien layanan pengelola pengguna admin `rs-backend-admin-manager` (F1-T65): hak minimum manage-users,
  siklus buat → undangan sekali pakai 24 jam → aktivasi (TOTP + password) → nonaktifkan → hapus;
- klien layanan pengambil event `rs-backend-event-reader` (F1-T34): hanya client credentials,
  `realm-management/view-events`, cakupan `kc-admin-api`; bentuk event LOGIN_ERROR yang dipetakan backend.

Jalur email (KC_CHECK_EMAIL_MODE):
- `relay` (mode ephemeral, F1-T36/ADR-026): email realm dikirim apa adanya lewat SMTP realm (STARTTLS) ke relay
  sungguhan, lalu ke tiruan SES yang memvalidasi SigV4; ditambah skenario kegagalan SES (Admin REST 500,
  "lupa password" mencatat EMAIL_SEND_FAILED), STARTTLS dimatikan dan pengirim di luar daftar izin ditolak, serta
  log relay/Keycloak tanpa alamat dan token.
- `sink` (mode compose): SMTP realm sementara diarahkan ke penangkap uji tanpa TLS (fixture), lalu dipulihkan.

Variabel lingkungan wajib: KC_CHECK_BASE_URL, KC_CHECK_ADMIN_USER, KC_CHECK_ADMIN_PASSWORD,
KC_CHECK_SINK_CONTAINER, KC_CHECK_SINK_PORT, KC_CHECK_EMAIL_MODE, dan nilai RS_KC_* yang sama dengan yang dipakai
saat konfigurasi diterapkan; mode relay juga KC_CHECK_RELAY_CONTAINER, KC_CHECK_KC_CONTAINER,
KC_CHECK_SES_CONFIG_SET. Skenario kode WhatsApp korporat berjalan bila KC_CHECK_OTP_CODE diisi (mode ephemeral, dan mode
compose dengan otp-relay compose, TD-200), bersama KC_CHECK_OTP_RELAY_CONTAINER, KC_CHECK_PG_CONTAINER,
KC_CHECK_KC_CONTAINER, KC_CHECK_OTP_TOKEN, dan KC_CHECK_OTP_MAC_KEY. KC_CHECK_WA_WAJIB=1 (disetel keycloak-check.sh di
kedua mode) membuat run keluar 2 bila KC_CHECK_OTP_CODE kosong; KC_CHECK_MIN_LULUS = batas bawah jumlah LULUS.
Nilai rahasia tidak pernah dicetak.
"""

import difflib
import email
import email.header
import hashlib
import html
import base64
import json
import os
import re
import secrets
import subprocess
import sys
import time
import uuid
import urllib.parse

sys.dont_write_bytecode = True  # tanpa __pycache__ di repo
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import kc_http as k  # noqa: E402
import keycloak_deploy_guard as penjaga_deploy  # noqa: E402

PESAN_SERAGAM = (
    "Email, password, atau kode tidak sesuai. Bila tidak dapat masuk, gunakan Lupa password atau hubungi "
    "Layanan Pelanggan."
)
JEDA = 1.2  # > Quick Login Check 1000 ms (KEPUTUSAN-190): percobaan lebih cepat memicu kunci 1 menit


def env(name):
    v = os.environ.get(name)
    if not v:
        print(f"variabel lingkungan wajib tidak ada: {name}", file=sys.stderr)
        sys.exit(2)
    return v


BASE = env("KC_CHECK_BASE_URL").rstrip("/")
ADMIN_USER = env("KC_CHECK_ADMIN_USER")
ADMIN_PASSWORD = env("KC_CHECK_ADMIN_PASSWORD")
SINK = env("KC_CHECK_SINK_CONTAINER")
SINK_PORT = env("KC_CHECK_SINK_PORT")
EMAIL_MODE = env("KC_CHECK_EMAIL_MODE")
if EMAIL_MODE not in ("relay", "sink"):
    print("KC_CHECK_EMAIL_MODE harus relay atau sink", file=sys.stderr)
    sys.exit(2)
RELAY = env("KC_CHECK_RELAY_CONTAINER") if EMAIL_MODE == "relay" else None
# Skenario kode WhatsApp korporat butuh otp-relay: mode ephemeral (relay uji) dan mode compose dengan otp-relay compose
# (TD-200, KEPUTUSAN-869). Terlepas dari jalur email: mode compose tetap memakai penangkap SMTP.
WA_AKTIF = bool(os.environ.get("KC_CHECK_OTP_CODE"))
# Review keamanan TD-200 T1 (KEPUTUSAN-871): mode yang mewajibkan skenario WhatsApp (keycloak-check.sh ephemeral dan
# compose menyetel KC_CHECK_WA_WAJIB=1) tidak boleh melewatinya diam-diam karena kode tetap tidak diteruskan.
WA_WAJIB = os.environ.get("KC_CHECK_WA_WAJIB") == "1"
if WA_WAJIB and not WA_AKTIF:
    print("KC_CHECK_WA_WAJIB=1 tetapi KC_CHECK_OTP_CODE kosong: skenario kode WhatsApp realm korporat tidak dapat "
          "dijalankan (otp-relay/kode tetap tidak diteruskan); berhenti tanpa melewatinya", file=sys.stderr)
    sys.exit(2)
# Batas bawah jumlah LULUS per mode (KEPUTUSAN-871): blok skenario yang hilang diam-diam membuat run GAGAL.
try:
    MIN_LULUS = int(os.environ.get("KC_CHECK_MIN_LULUS") or "1")
except ValueError:
    print("KC_CHECK_MIN_LULUS harus bilangan bulat", file=sys.stderr)
    sys.exit(2)
KC_CONTAINER = env("KC_CHECK_KC_CONTAINER") if EMAIL_MODE == "relay" or WA_AKTIF else None
SES_CONFIG_SET = env("KC_CHECK_SES_CONFIG_SET") if EMAIL_MODE == "relay" else None
RINCI = os.environ.get("KC_CHECK_RINCI") == "1"
# S11 (catatan review kode TD-204): log Keycloak dibaca sejak run ini dimulai (`docker logs --since`), sehingga di mode compose
# baris dari run sebelumnya tidak ikut dinilai.
MULAI_UJI = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - 5))

# Audiens API backend per realm (AUTH_*_AUDIENCE di konfigurasi rs-backend; CR-028, TD-176).
# Realm `nakes` (EN-17 bagian backend, KEPUTUSAN-1497): audiens `rs-health-worker-api` (pola nama audiens realm lain).
AUDIENS_API = {"pasien": "rs-patient-api", "admin": "rs-backoffice-api", "korporat": "rs-corporate-api",
               "nakes": "rs-health-worker-api"}

KLIEN = {
    "pasien": {
        "client_id": "rs-pasien-mobile",
        "redirect": env("RS_KC_PASIEN_MOBILE_REDIRECT_URI"),
        "secret": None,
    },
    "admin": {
        "client_id": "rs-backoffice-bff",
        "redirect": env("RS_KC_BACKOFFICE_BFF_REDIRECT_URI"),
        "secret": env("RS_KC_BACKOFFICE_BFF_SECRET"),
    },
    "korporat": {
        "client_id": "rs-korporat-bff",
        "redirect": env("RS_KC_KORPORAT_BFF_REDIRECT_URI"),
        "secret": env("RS_KC_KORPORAT_BFF_SECRET"),
    },
    # EN-17: klien publik aplikasi Flutter tenaga kesehatan, PKCE lewat browser sistem (ADR-011 butir 7).
    "nakes": {
        "client_id": "rs-nakes-mobile",
        "redirect": env("RS_KC_NAKES_MOBILE_REDIRECT_URI"),
        "secret": None,
    },
}
KLIEN_LAIN = {
    "admin": [("rs-portal-bff", env("RS_KC_PORTAL_BFF_REDIRECT_URI"), False)],
    "pasien": [],
    "korporat": [],
    "nakes": [],
}
# Post logout redirect eksplisit (permintaan pemilik, Telegram 2026-12-09 08:10 UTC): aplikasi pasien kembali ke aplikasi
# sesudah RP-initiated logout. Keycloak 26.8.2 menyimpannya di atribut klien `post.logout.redirect.uris` (pemisah `##`).
POST_LOGOUT = {"rs-pasien-mobile": KLIEN["pasien"]["redirect"], "rs-nakes-mobile": KLIEN["nakes"]["redirect"]}
# korporat: idle 30 menit (US-1904 AC6, NFR-SEC-04), mutlak 12 jam (F1-T85). pasien: 30 hari idle / 90 hari mutlak
# (ADR-011 butir 7, ditegaskan KEPUTUSAN-1348; tempat ubah = ssoSession* di infra/keycloak/realms/pasien.json).
# nakes: 7 hari idle / 30 hari mutlak (ADR-011 butir 7, "Tenaga kesehatan mobile"; EN-17).
SESI = {"pasien": (2592000, 7776000), "admin": (1800, 43200), "korporat": (1800, 43200), "nakes": (604800, 2592000)}
# Ingat perangkat (CR-044, `[USER]` 2026-11-28: kotak ditampilkan B 16:58, batas sesi A 17:15): hanya korporat yang mengaktifkan rememberMe, dengan batas idle/mutlak
# SAMA dengan batas biasa (NFR-SEC-04, US-1904 AC6, ADR-011 butir 7); realm lain tetap mati dan tidak memakai nilai khusus.
INGAT_PERANGKAT = {"pasien": False, "admin": False, "korporat": True, "nakes": False}

# F1-T76 (CR-017, US-103 AC6): ubah password saat login lewat AIA kc_action=UPDATE_PASSWORD di realm ini. Realm
# `korporat` di luar cakupan task (kebijakan password-nya tidak diubah). Faktor kedua mengikuti realm: TOTP di admin,
# kode WhatsApp di pasien (CR-048 B48-T3).
UBAH_PASSWORD_AIA = ("pasien", "admin", "nakes")

LULUS = 0
GAGAL = 0


def periksa(kondisi, pesan, rincian=""):
    global LULUS, GAGAL
    if kondisi:
        LULUS += 1
        if RINCI:
            print(f"  LULUS {pesan}")
    else:
        GAGAL += 1
        print(f"  GAGAL {pesan}" + (f" ({rincian})" if rincian else ""), file=sys.stderr)
    return bool(kondisi)


# --------------------------------------------------------------------------------------------- Admin REST


class Admin:
    def __init__(self):
        self._token = None
        self._exp = 0

    def token(self):
        if time.time() > self._exp:
            r = k.request(
                "POST",
                BASE + "/realms/master/protocol/openid-connect/token",
                form={"grant_type": "password", "client_id": "admin-cli", "username": ADMIN_USER, "password": ADMIN_PASSWORD},
            )
            if r.status != 200:
                print(f"login admin master gagal: HTTP {r.status}", file=sys.stderr)
                sys.exit(1)
            self._token = r.json()["access_token"]
            self._exp = time.time() + 30
        return self._token

    def call(self, method, path, body=None):
        return k.request(method, BASE + "/admin/realms/" + path, data=body, headers={"Authorization": "Bearer " + self.token()})

    def get(self, path):
        r = self.call("GET", path)
        if r.status != 200:
            raise RuntimeError(f"GET {path} -> HTTP {r.status}")
        return r.json()


ADMIN = Admin()
USER_UJI = []  # (realm, id)


class UserUji:
    def __init__(self, realm, tag, email_terverifikasi=True):
        self.realm = realm
        self.email = f"t31-{tag}-{secrets.token_hex(4)}@uji.invalid"
        self.password = "Uji-" + secrets.token_urlsafe(12)
        self.otp_key = None
        self.recovery = []
        self._dipakai = set()
        r = ADMIN.call(
            "POST",
            f"{realm}/users",
            {
                "username": self.email,
                "email": self.email,
                "emailVerified": email_terverifikasi,
                "enabled": True,
                "credentials": [{"type": "password", "value": self.password, "temporary": False}],
            },
        )
        if r.status != 201:
            raise RuntimeError(f"gagal membuat user uji di {realm}: HTTP {r.status} {r.body[:200]}")
        self.id = r.location.rsplit("/", 1)[1]
        USER_UJI.append((realm, self.id))

    def otp(self):
        """Kode TOTP yang belum dipakai di jendela ±1 (otpPolicyCodeReusable=false, look-ahead 1)."""
        now = int(time.time() // 30)
        # Menaik saja (-1, 0, +1): Keycloak menolak kode berjendela lebih lama dari kode yang terakhir dipakai
        # sehingga pola 0, +1, lalu -1 membuat uji tidak stabil (terlihat setelah F1-T35 menggeser waktu).
        for off in (-1, 0, 1):
            if now + off > max(self._dipakai, default=-1):
                self._dipakai.add(now + off)
                return k.totp(self.otp_key, offset=off)
        time.sleep(31)
        return self.otp()

    def kode_salah(self):
        """Kode 6 digit yang pasti tidak valid di jendela ±1 saat ini (tanpa memakai slot kode valid)."""
        now = int(time.time() // 30)
        valid = {k.totp(self.otp_key, at=(now + off) * 30) for off in (-2, -1, 0, 1, 2)}
        return next(c for c in ("000000", "111111", "222222", "333333", "444444", "555555") if c not in valid)


# ------------------------------------------------------------------------------------------ alur browser


def mulai(realm, browser=None, pkce=True, klien=None, ekstra=None):
    kl = klien or KLIEN[realm]
    b = browser or k.Browser(BASE)
    verifier, challenge = k.pkce_pair()
    q = {"client_id": kl["client_id"], "response_type": "code", "scope": "openid", "redirect_uri": kl["redirect"], "state": secrets.token_hex(8)}
    if pkce:
        q.update({"code_challenge": challenge, "code_challenge_method": "S256"})
    q.update(ekstra or {})
    r = b.open(f"{BASE}/realms/{realm}/protocol/openid-connect/auth?" + urllib.parse.urlencode(q))
    return b, verifier, r


def ikuti(b, r):
    """Ikuti redirect di dalam Keycloak; berhenti di halaman atau di redirect ke klien."""
    while r.location and r.location.startswith(BASE):
        r = b.open(r.location)
    return r


def kode_dari(r, realm):
    if r.status in (302, 303) and r.location and r.location.startswith(KLIEN[realm]["redirect"]):
        q = urllib.parse.parse_qs(urllib.parse.urlsplit(r.location).query)
        return q.get("code", [None])[0]
    return None


def kirim_password(b, r, email_, password):
    p = k.Page(r.body)
    f = p.form("kc-form-login")
    if not f:
        raise RuntimeError("formulir login tidak ditemukan")
    time.sleep(JEDA)
    return ikuti(b, b.open(f["action"], {"username": email_, "password": password, "credentialId": ""}))


def kirim_otp(b, r, kode):
    p = k.Page(r.body)
    f = p.form("kc-otp-login-form")
    if not f:
        raise RuntimeError("formulir OTP tidak ditemukan")
    time.sleep(JEDA)
    return ikuti(b, b.open(f["action"], dict(f["inputs"], otp=kode)))


# A32-T6 (ADR-032 butir 2) dan CR-048 B48-T3 (KEPUTUSAN-1340): realm korporat dan pasien memakai kode WhatsApp
# (rs-wa-otp-form) sebagai faktor kedua; admin tetap TOTP (TD-450). Sama dengan keycloak_deploy_guard.REALM_WA dan
# provider WaRealm.SERVED.
# B48-T4 (EN-17): realm nakes memakai kode WhatsApp sejak dibuat. Sama dengan keycloak_deploy_guard.REALM_WA.
REALM_WA = ("korporat", "pasien", "nakes")
FORM_F2 = {"pasien": "kc-rs-wa-otp-form", "admin": "kc-otp-login-form", "korporat": "kc-rs-wa-otp-form",
           "nakes": "kc-rs-wa-otp-form"}
# Mode kode pemulihan per realm (atribut realm rs-wa-recovery-codes, KEPUTUSAN-1341): wajib untuk staf, termasuk tenaga
# kesehatan; opsional untuk pasien dan HR (Q48-2 = B, KEPUTUSAN-664).
KODE_PEMULIHAN_WAJIB = ("nakes",)


def kirim_f2(realm, b, r, kode):
    """Kirim kode faktor kedua realm (kode WhatsApp di korporat, TOTP di realm lain)."""
    if realm in REALM_WA:
        # TD-204 (KEPUTUSAN-872): kode WhatsApp selalu formulir pertama sesudah password, juga bagi HR yang menyimpan kode
        # pemulihan; tidak ada perpindahan diam-diam lewat "Coba cara lain" (halaman lain = galat, terlihat di skenario).
        return kirim_kode_wa(b, r, kode)[2]
    return kirim_otp(b, r, kode)


def formulir_f2(realm, r):
    """Halaman faktor kedua realm. Korporat: selalu kode WhatsApp lebih dulu (TD-204, KEPUTUSAN-872), juga bagi HR yang
    menyimpan kode pemulihan; kode pemulihan sebagai halaman pertama dihitung salah."""
    return k.Page(r.body).form(FORM_F2[realm]) is not None


def kode_f2_benar(realm, user):
    return OTP_KODE if realm in REALM_WA else user.otp()


def kode_f2_salah(realm, user):
    if realm in REALM_WA:
        return "ZZZZZZ" if OTP_KODE != "ZZZZZZ" else "YYYYYY"
    return user.kode_salah()


def atur_atribut(realm, uid, **attr):
    """Ubah atribut pengguna lewat Admin REST (nilai None = hapus); atribut lain dipertahankan. True bila tersimpan."""
    rep = ADMIN.get(f"{realm}/users/{uid}")
    a = dict(rep.get("attributes") or {})
    for n, v in attr.items():
        if v is None:
            a.pop(n, None)
        else:
            a[n] = [v]
    rep["attributes"] = a
    if ADMIN.call("PUT", f"{realm}/users/{uid}", rep).status != 204:
        return False
    simpan = ADMIN.get(f"{realm}/users/{uid}").get("attributes") or {}
    return all((simpan.get(n) == [v]) if v is not None else (n not in simpan) for n, v in attr.items())


def atur_atribut_db(realm, uid, nama, nilai):
    """Atribut yang tidak dapat ditulis admin (`rs_wa_recovery_bound_at`, edit kosong; hanya provider) ditulis langsung
    ke basis data Keycloak uji, lalu cache pengguna realm dibersihkan. Butuh PG_KC (ephemeral, atau compose dengan otp-relay). True bila terbaca."""
    if not PG_KC:
        return False
    sql = ("DELETE FROM user_attribute WHERE user_id = :'uid' AND name = :'nama'; "
           "INSERT INTO user_attribute (id, name, value, user_id) VALUES (:'id', :'nama', :'nilai', :'uid');")
    r = subprocess.run(["docker", "exec", "-i", PG_KC, "psql", "-h", "127.0.0.1", "-U", "keycloak", "-d", "keycloak", "-v", "ON_ERROR_STOP=1",
                        "-v", f"uid={uid}", "-v", f"nama={nama}", "-v", f"nilai={nilai}", "-v", f"id={uuid.uuid4()}"],
                       input=sql, capture_output=True, text=True)
    if r.returncode != 0:
        print(f"  INFO [{realm}] atur_atribut_db gagal: {r.stderr.strip()[:300]}")
        return False
    ADMIN.call("POST", f"{realm}/clear-user-cache")
    return (ADMIN.get(f"{realm}/users/{uid}").get("attributes") or {}).get(nama) == [nilai]


def user_wa(realm, tag, email_terverifikasi=True, **attr):
    """User uji korporat bernomor WhatsApp terverifikasi (atribut resmi user profile A32-T6) ditambah atribut lain."""
    u = UserUji(realm, tag, email_terverifikasi=email_terverifikasi)
    u.nomor = attr.pop("rs_wa_phone", nomor_uji())
    if not atur_atribut(realm, u.id, rs_wa_phone=u.nomor, **attr):
        raise RuntimeError("atribut rs_wa_* user uji tidak tersimpan")
    return u


def daftar_mfa(b, r, user):
    """Selesaikan Configure OTP lalu kode pemulihan. Mengembalikan respons setelahnya."""
    p = k.Page(r.body)
    f = p.form("kc-totp-settings-form")
    if not f:
        raise RuntimeError("halaman Configure OTP tidak muncul")
    user.otp_key = f["inputs"]["totpSecret"]
    time.sleep(JEDA)
    r = ikuti(b, b.open(f["action"], dict(f["inputs"], totp=user.otp(), userLabel="uji")))
    return r


def simpan_kode_pemulihan(b, r, user):
    p = k.Page(r.body)
    f = p.form("kc-recovery-codes-settings-form")
    if not f:
        return None
    user.recovery = f["inputs"]["generatedRecoveryAuthnCodes"].split(",")
    return ikuti(b, b.open(f["action"], dict(f["inputs"], kcRecoveryCodesConfirmationCheck="on")))


def tukar_kode(realm, code, verifier, klien=None, secret_override=None, tanpa_secret=False):
    kl = klien or KLIEN[realm]
    form = {"grant_type": "authorization_code", "client_id": kl["client_id"], "code": code, "redirect_uri": kl["redirect"], "code_verifier": verifier}
    secret = secret_override if secret_override is not None else kl["secret"]
    if secret and not tanpa_secret:
        form["client_secret"] = secret
    return k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/token", form=form)


def segarkan(realm, refresh_token):
    kl = KLIEN[realm]
    form = {"grant_type": "refresh_token", "client_id": kl["client_id"], "refresh_token": refresh_token}
    if kl["secret"]:
        form["client_secret"] = kl["secret"]
    return k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/token", form=form)


def login_wa_lengkap(realm, user):
    """A32-T6: user korporat baru bernomor: password -> kode WhatsApp -> kode pemulihan (aksi tingkat pengguna, prioritas
    48) -> kode otorisasi; token memuat amr pwd dan wa_otp. Mengembalikan token."""
    if not getattr(user, "nomor", None):
        user.nomor = nomor_uji()
        if not atur_atribut(realm, user.id, rs_wa_phone=user.nomor):
            raise RuntimeError("rs_wa_phone user uji tidak tersimpan")
    rep = ADMIN.get(f"{realm}/users/{user.id}")
    ADMIN.call("PUT", f"{realm}/users/{user.id}", dict(rep, requiredActions=["CONFIGURE_RECOVERY_AUTHN_CODES"]))
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, user.email, user.password)
    periksa(kode_dari(r, realm) is None and k.Page(r.body).form("kc-rs-wa-otp-form") is not None,
            f"[{realm}] login password benar berhenti di halaman kode WhatsApp, tanpa kode otorisasi")
    r = kirim_f2(realm, b, r, OTP_KODE)
    periksa(k.Page(r.body).form("kc-recovery-codes-settings-form") is not None and kode_dari(r, realm) is None,
            f"[{realm}] sesudah kode WhatsApp, aksi kode pemulihan berjalan sebelum kode otorisasi")
    r = simpan_kode_pemulihan(b, r, user)
    code = kode_dari(r, realm) if r is not None else None
    periksa(code is not None and len(user.recovery) == 12, f"[{realm}] kode otorisasi terbit sesudah kode WhatsApp dan 12 kode pemulihan")
    if code is None:
        return None
    t = tukar_kode(realm, code, verifier)
    periksa(t.status == 200 and "access_token" in t.json(), f"[{realm}] penukaran kode dengan PKCE berhasil", f"HTTP {t.status}")
    if t.status != 200:
        return None
    amr = klaim(t.json()["access_token"]).get("amr")
    periksa(amr == ["pwd", "wa_otp"], f"[{realm}] token akses memuat amr [pwd, wa_otp] (ADR-032 butir 2, A32-T7)", str(amr))
    return t.json()


def login_mfa_lengkap(realm, user):
    """User baru: password -> Configure OTP -> kode pemulihan -> kode otorisasi. Mengembalikan token."""
    if realm in REALM_WA:
        return login_wa_lengkap(realm, user)
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, user.email, user.password)
    periksa(kode_dari(r, realm) is None and k.Page(r.body).form("kc-totp-settings-form") is not None,
            f"[{realm}] login pertama dengan password benar berhenti di Configure OTP, tanpa kode otorisasi")
    r = daftar_mfa(b, r, user)
    periksa(k.Page(r.body).form("kc-recovery-codes-settings-form") is not None and kode_dari(r, realm) is None,
            f"[{realm}] setelah TOTP terdaftar, kode pemulihan wajib dibuat sebelum kode otorisasi terbit (KEPUTUSAN-203)")
    u = ADMIN.get(f"{realm}/users/{user.id}")
    periksa("CONFIGURE_RECOVERY_AUTHN_CODES" in (u.get("requiredActions") or []),
            f"[{realm}] kewajiban kode pemulihan tersimpan sebagai required action user (tidak hilang bila login ditinggalkan)")
    r = simpan_kode_pemulihan(b, r, user)
    code = kode_dari(r, realm) if r is not None else None
    periksa(code is not None and len(user.recovery) == 12, f"[{realm}] kode otorisasi terbit setelah TOTP dan 12 kode pemulihan tersimpan")
    if code is None:
        return None
    t = tukar_kode(realm, code, verifier)
    periksa(t.status == 200 and "access_token" in t.json(), f"[{realm}] penukaran kode dengan PKCE berhasil", f"HTTP {t.status}")
    return t.json() if t.status == 200 else None


# ------------------------------------------------------------------------------------- pemeriksaan config


def flow_exec(realm, alias):
    return ADMIN.get(f"{realm}/authentication/flows/{urllib.parse.quote(alias)}/executions")


def ra_aktif(realm, alias):
    return any(a.get("alias") == alias and a.get("enabled") is True for a in ADMIN.get(f"{realm}/authentication/required-actions"))


def cek_alur_totp(realm):
    """Alur dan aksi wajib MFA TOTP realm pasien dan admin (KEPUTUSAN-199, KEPUTUSAN-203)."""
    # Alur browser: OTP/kode pemulihan bila terdaftar; bila tidak, OTP REQUIRED (Configure OTP dipaksa).
    bx = flow_exec(realm, "rs-browser-mfa")
    prov = [(e.get("providerId"), e.get("requirement"), e.get("displayName")) for e in bx]
    periksa(("auth-otp-form", "REQUIRED", "OTP Form") in prov and ("auth-recovery-authn-code-form", "ALTERNATIVE", "Recovery Authentication Code Form") in prov
            and not any(p_ == "auth-otp-form" and r_ == "DISABLED" for p_, r_, _ in prov)
            and not any(p_ in ("identity-provider-redirector", "auth-spnego") for p_, _, _ in prov),
            f"[{realm}] alur browser memuat OTP REQUIRED (cabang belum terdaftar) dan kode pemulihan, tanpa IdP/Kerberos", str(prov))
    rx = flow_exec(realm, "rs-reset-credentials-mfa")
    rprov = [e.get("providerId") for e in rx]
    periksa("reset-otp" not in rprov and "auth-otp-form" in rprov and "reset-password" in rprov
            and rprov.index("auth-otp-form") < rprov.index("reset-password"),
            f"[{realm}] alur atur ulang: OTP diminta sebelum password baru, tanpa langkah Reset OTP (KEPUTUSAN-199)", str(rprov))
    em = next((e for e in rx if e.get("providerId") == "reset-credential-email"), {})
    cfg = ADMIN.get(f"{realm}/authentication/config/{em['authenticationConfig']}") if em.get("authenticationConfig") else {}
    periksa((cfg.get("config") or {}).get("force-login") == "true",
            f"[{realm}] atur ulang password: 'Force login after reset' aktif, pengguna tidak otomatis masuk (US-103 AC4d)", str(cfg.get("config")))
    dx = flow_exec(realm, "rs-direct-grant-mfa")
    periksa(any(e.get("providerId") == "direct-grant-validate-otp" and e.get("requirement") == "REQUIRED" for e in dx),
            f"[{realm}] alur direct grant mewajibkan OTP tanpa syarat")

    ra = {a["alias"]: a for a in ADMIN.get(f"{realm}/authentication/required-actions")}
    totp = ra.get("CONFIGURE_TOTP", {})
    periksa(totp.get("enabled") is True and (totp.get("config") or {}).get("add-recovery-codes") == "true",
            f"[{realm}] Configure OTP aktif dengan 'Add Recovery Codes' (KEPUTUSAN-203)")
    periksa(ra.get("CONFIGURE_RECOVERY_AUTHN_CODES", {}).get("enabled") is True, f"[{realm}] required action kode pemulihan aktif")
    periksa(ra.get("UPDATE_EMAIL", {}).get("enabled") is False, f"[{realm}] Update Email lewat Keycloak mati (ADR-011 butir 6)")
    periksa(ra.get("VERIFY_EMAIL", {}).get("enabled") is True
            and ra.get("VERIFY_EMAIL", {}).get("priority", 999) < totp.get("priority", -1),
            f"[{realm}] Verify Email berjalan sebelum Configure OTP (prioritas lebih kecil; cegah pre-account hijack)")


def cek_konfigurasi(realm):
    d = ADMIN.get(realm)
    print(f"== [{realm}] konfigurasi realm (Admin REST)")
    periksa(d.get("registrationAllowed") is False, f"[{realm}] User Registration mati (KEPUTUSAN-201, UP-73 §2.7)")
    periksa(d.get("editUsernameAllowed") is False and d.get("registrationEmailAsUsername") is True, f"[{realm}] email sebagai username, tidak dapat diubah pengguna")
    periksa(d.get("verifyEmail") is True and d.get("resetPasswordAllowed") is True, f"[{realm}] verifikasi email wajib, lupa password tersedia")
    bf = {k_: d.get(k_) for k_ in ("bruteForceProtected", "permanentLockout", "maxTemporaryLockouts", "bruteForceStrategy", "failureFactor",
                                   "waitIncrementSeconds", "maxFailureWaitSeconds", "maxDeltaTimeSeconds", "quickLoginCheckMilliSeconds",
                                   "minimumQuickLoginWaitSeconds")}
    periksa(bf == {"bruteForceProtected": True, "permanentLockout": False, "maxTemporaryLockouts": 0, "bruteForceStrategy": "LINEAR",
                   "failureFactor": 5, "waitIncrementSeconds": 900, "maxFailureWaitSeconds": 900, "maxDeltaTimeSeconds": 43200,
                   "quickLoginCheckMilliSeconds": 1000, "minimumQuickLoginWaitSeconds": 60},
            f"[{realm}] brute force sementara: 5 gagal, kunci 15 menit, linear, Max Wait 15 menit (KEPUTUSAN-190)", str(bf))
    periksa(d.get("revokeRefreshToken") is True and d.get("refreshTokenMaxReuse") == 0, f"[{realm}] Revoke Refresh Token aktif, pemakaian ulang 0")
    periksa(d.get("accessTokenLifespan") == 300, f"[{realm}] token akses 5 menit")
    periksa((d.get("ssoSessionIdleTimeout"), d.get("ssoSessionMaxLifespan")) == SESI[realm],
            f"[{realm}] sesi idle/mutlak {SESI[realm]} detik (ADR-011 butir 7)", f"{d.get('ssoSessionIdleTimeout')}/{d.get('ssoSessionMaxLifespan')}")
    ingat = d.get("rememberMe") is True
    periksa(ingat == INGAT_PERANGKAT[realm], f"[{realm}] rememberMe ({'aktif' if INGAT_PERANGKAT[realm] else 'mati'}, CR-044)", str(d.get("rememberMe")))
    idle_ingat, mutlak_ingat = d.get("ssoSessionIdleTimeoutRememberMe"), d.get("ssoSessionMaxLifespanRememberMe")
    if INGAT_PERANGKAT[realm]:
        # Eksplisit dan sama dengan batas biasa: nilai 0 jatuh ke batas biasa dan lebih lama TIDAK boleh (NFR-SEC-04).
        periksa((idle_ingat, mutlak_ingat) == SESI[realm] and idle_ingat <= 1800 and mutlak_ingat <= 43200,
                f"[{realm}] batas idle/mutlak ingat perangkat eksplisit sama dengan batas biasa {SESI[realm]} (NFR-SEC-04, AC6)",
                f"{idle_ingat}/{mutlak_ingat}")
    else:
        periksa(not idle_ingat and not mutlak_ingat, f"[{realm}] tidak ada batas sesi ingat perangkat khusus", f"{idle_ingat}/{mutlak_ingat}")
    periksa(d.get("actionTokenGeneratedByUserLifespan") == 3600, f"[{realm}] tautan atur ulang password 60 menit (ADR-011 butir 4)")
    otp = (d.get("otpPolicyType"), d.get("otpPolicyAlgorithm"), d.get("otpPolicyDigits"), d.get("otpPolicyPeriod"), d.get("otpPolicyCodeReusable"))
    periksa(otp == ("totp", "HmacSHA1", 6, 30, False), f"[{realm}] kebijakan OTP TOTP SHA1 6 digit 30 detik, kode tidak dapat dipakai ulang (KEPUTUSAN-85)", str(otp))
    pol = d.get("passwordPolicy") or ""
    periksa(all(x in pol for x in ("length(8)", "maxLength(128)", "notEmail(", "hashAlgorithm(argon2)")),
            f"[{realm}] kebijakan password 8-128, bukan email, hash Argon2 (KEPUTUSAN-188, sebagian)", pol)
    if realm in UBAH_PASSWORD_AIA:
        # F1-T76 (KEPUTUSAN-585): UpdatePassword.getMaxAuthAge 26.8.2 membaca maxAuthAge kebijakan password; 0 berarti
        # setiap kc_action=UPDATE_PASSWORD memaksa autentikasi ulang penuh, apa pun parameter permintaan klien.
        periksa("maxAuthAge(0)" in pol and ra_aktif(realm, "UPDATE_PASSWORD"),
                f"[{realm}] ubah password saat login selalu memaksa autentikasi ulang: maxAuthAge(0), Update Password aktif (F1-T76)", pol)
        # Masukan keputusan F1-T75 (daftar ulang TOTP): keadaan aksi bawaan delete_credential dan CONFIGURE_TOTP di realm.
        semua_ra = {a["alias"]: a for a in ADMIN.get(f"{realm}/authentication/required-actions")}
        if realm in REALM_WA:
            # CR-048 B48-T3 (TD-113, KEPUTUSAN-656): pasien tidak dapat menghapus kredensial sendiri lewat AIA.
            periksa(semua_ra.get("delete_credential", {}).get("enabled") is False,
                    f"[{realm}] required action delete_credential terdaftar dan mati (TD-113)",
                    str(semua_ra.get("delete_credential", {}).get("enabled")))
        print(f"  INFO [{realm}] required action delete_credential: "
              f"{({x: semua_ra['delete_credential'].get(x) for x in ('enabled', 'config')} if 'delete_credential' in semua_ra else 'tidak terdaftar')}; "
              f"CONFIGURE_TOTP config: {semua_ra.get('CONFIGURE_TOTP', {}).get('config')}")
    smtp = d.get("smtpServer") or {}
    periksa(smtp.get("starttls") == "true" and smtp.get("ssl") == "false" and smtp.get("auth") == "false"
            and "debug" not in smtp and "password" not in smtp
            and smtp.get("host") == os.environ.get("RS_KC_SMTP_HOST") and smtp.get("port") == os.environ.get("RS_KC_SMTP_PORT"),
            f"[{realm}] SMTP ke relay ADR-026: STARTTLS wajib, tanpa debug, tanpa password di realm (KEPUTUSAN-231)",
            str({x: smtp.get(x) for x in ("host", "port", "starttls", "ssl", "auth")}))
    periksa(d.get("eventsEnabled") is True and d.get("eventsExpiration") == 604800 and d.get("adminEventsEnabled") is True
            and d.get("adminEventsDetailsEnabled") is False,
            f"[{realm}] event login dan admin disimpan 7 hari, tanpa detail representasi (ADR-011 butir 10)")
    periksa(d.get("eventsListeners") == ["jboss-logging", "email"] and d.get("emailTheme") == TEMA_EMAIL[realm],
            f"[{realm}] listener event email aktif dengan tema email {TEMA_EMAIL[realm]} (pemberitahuan password diubah, TD-27)",
            str((d.get("eventsListeners"), d.get("emailTheme"))))
    periksa((d.get("browserFlow"), d.get("resetCredentialsFlow"), d.get("directGrantFlow")) == ("rs-browser-mfa", "rs-reset-credentials-mfa", "rs-direct-grant-mfa"),
            f"[{realm}] alur browser, atur ulang, dan direct grant memakai alur MFA kustom")

    if realm in REALM_WA:
        cek_alur_wa(realm)
    else:
        cek_alur_totp(realm)

    up = ADMIN.get(f"{realm}/users/profile")
    attrs = {a["name"]: a for a in up.get("attributes", [])}
    periksa(attrs.get("email", {}).get("permissions", {}).get("edit") == ["admin"]
            and attrs.get("username", {}).get("permissions", {}).get("edit") == ["admin"]
            and "firstName" not in attrs and "lastName" not in attrs,
            f"[{realm}] profil user: email/username hanya diubah admin (lewat backend), Keycloak hanya menyimpan email (ADR-011 butir 6)")

    klien = ADMIN.get(f"{realm}/clients")
    periksa(all(c.get("directAccessGrantsEnabled") is not True for c in klien) and all(c.get("implicitFlowEnabled") is not True for c in klien),
            f"[{realm}] tidak ada klien dengan grant password atau implicit",
            str([c["clientId"] for c in klien if c.get("directAccessGrantsEnabled") or c.get("implicitFlowEnabled")]))
    target = [(KLIEN[realm]["client_id"], KLIEN[realm]["redirect"], KLIEN[realm]["secret"] is None)] + KLIEN_LAIN[realm]
    for cid, redirect, publik in target:
        c = next((c for c in klien if c["clientId"] == cid), None)
        ok = (c is not None and c.get("publicClient") is publik and c.get("standardFlowEnabled") is True
              and (c.get("attributes") or {}).get("pkce.code.challenge.method") == "S256"
              and c.get("redirectUris") == [redirect] and c.get("serviceAccountsEnabled") is False
              and c.get("fullScopeAllowed") is False)
        periksa(ok, f"[{realm}] klien {cid}: {'publik' if publik else 'rahasia'}, Authorization Code + PKCE S256, redirect tepat satu")
        if cid in POST_LOGOUT:
            nilai = ((c or {}).get("attributes") or {}).get("post.logout.redirect.uris")
            periksa(nilai == POST_LOGOUT[cid] and "##" not in (nilai or "") and "*" not in (nilai or ""),
                    f"[{realm}] klien {cid}: post logout redirect tepat satu, sama dengan redirect login, tanpa wildcard", str(nilai))
        if c is not None and not publik:
            s = ADMIN.get(f"{realm}/clients/{c['id']}/client-secret")
            want = os.environ.get("RS_KC_" + cid.replace("rs-", "").replace("-", "_").upper() + "_SECRET")
            periksa(s.get("value") == want, f"[{realm}] klien {cid}: secret berasal dari variabel lingkungan saat penerapan")

    # CR-028, TD-176: token akses klien login wajib beraudiens API backend; tanpa mapper API menolak token (wrong_audience).
    aud = AUDIENS_API.get(realm)
    if aud is not None:
        cid = KLIEN[realm]["client_id"]
        c = next((c for c in klien if c["clientId"] == cid), {})
        pm = c.get("protocolMappers") or []
        am = [m for m in pm if m.get("protocolMapper") == "oidc-audience-mapper"]
        cfg = (am[0].get("config") or {}) if len(am) == 1 else {}
        # A32-T6: korporat juga memuat mapper amr (hanya access token, diperiksa cek_alur_wa).
        lain = [m for m in pm if m.get("protocolMapper") != "oidc-audience-mapper"]
        izin = [m for m in lain if realm in REALM_WA and m.get("protocolMapper") == "oidc-amr-mapper"]
        periksa(len(pm) - len(izin) == 1 and len(am) == 1 and cfg.get("included.custom.audience") == aud
                and cfg.get("access.token.claim") == "true" and cfg.get("id.token.claim") == "false",
                f"[{realm}] klien {cid}: satu audience mapper ke {aud}, hanya di access token (CR-028)", str(cfg))


# ------------------------------------------------------------------------------------- pemeriksaan perilaku


def cek_pendaftaran_mati(realm):
    kl = KLIEN[realm]
    b, _, r = mulai(realm)
    p = k.Page(r.body)
    periksa(p.form("kc-form-login") is not None and not any("registration" in (h or "") for _, h in p.links),
            f"[{realm}] halaman login tanpa tautan pendaftaran")
    v, c = k.pkce_pair()
    q = urllib.parse.urlencode({"client_id": kl["client_id"], "response_type": "code", "scope": "openid", "redirect_uri": kl["redirect"],
                                "code_challenge": c, "code_challenge_method": "S256"})
    r = ikuti(b, b.open(f"{BASE}/realms/{realm}/protocol/openid-connect/registrations?" + q))
    p = k.Page(r.body)
    periksa(p.form("kc-register-form") is None, f"[{realm}] endpoint pendaftaran bawaan tidak menampilkan formulir pendaftaran", f"HTTP {r.status}")


def cek_pkce_wajib(realm):
    for cid, redirect in [(KLIEN[realm]["client_id"], KLIEN[realm]["redirect"])] + [(c, r) for c, r, _ in KLIEN_LAIN[realm]]:
        _, _, r = mulai(realm, pkce=False, klien={"client_id": cid, "redirect": redirect})
        loc = r.location or ""
        periksa(r.status in (302, 303) and "error=invalid_request" in loc and "code=" not in loc,
                f"[{realm}] klien {cid}: permintaan otorisasi tanpa PKCE ditolak", f"HTTP {r.status}")


def _logout(realm, b, **q):
    """GET end_session_endpoint (RP-initiated logout) dari browser uji; redirect di dalam Keycloak diikuti."""
    return ikuti(b, b.open(f"{BASE}/realms/{realm}/protocol/openid-connect/logout?" + urllib.parse.urlencode(q)))


def _logout_ditolak(r, lain):
    return r.status == 400 and not (r.location or "").startswith(lain)


def cek_logout_aplikasi(realm):
    """RP-initiated logout aplikasi pasien (OIDC RP-Initiated Logout 1.0): hanya post_logout_redirect_uri yang terdaftar
    (sama persis dengan redirect login) yang diikuti; nilai lain ditolak 400 dan sesi tidak diakhiri."""
    print(f"== [{realm}] logout aplikasi: post_logout_redirect_uri")
    cid = KLIEN[realm]["client_id"]
    tujuan = POST_LOGOUT[cid]
    lain = ["https://contoh.invalid/keluar", tujuan + "x", tujuan + "/lain", "http://127.0.0.1/keluar"]
    for uri in lain:
        r = _logout(realm, k.Browser(BASE), client_id=cid, post_logout_redirect_uri=uri)
        periksa(_logout_ditolak(r, uri), f"[{realm}] logout {cid} dengan post_logout_redirect_uri tak terdaftar ditolak: {uri}",
                f"HTTP {r.status} {r.location or ''}")
    state = secrets.token_hex(8)
    r = _logout(realm, k.Browser(BASE), client_id=cid, post_logout_redirect_uri=tujuan, state=state)
    periksa(r.status in (302, 303) and r.location == f"{tujuan}?state={state}",
            f"[{realm}] logout {cid} tanpa sesi dengan post_logout_redirect_uri terdaftar kembali ke aplikasi", f"HTTP {r.status} {r.location}")
    if realm in REALM_WA and not WA_AKTIF:
        print(f"== [{realm}] logout aplikasi dengan sesi: butuh otp-relay (mode ephemeral, atau compose profil otp)")
        return
    user = UserUji(realm, "logout")
    tok = login_mfa_lengkap(realm, user)
    if not periksa(tok is not None and "id_token" in tok, f"[{realm}] login untuk uji logout aplikasi menerbitkan ID token"):
        return
    # Negatif dengan id_token_hint sah: tujuan lain tetap ditolak dan sesi tetap hidup.
    r = _logout(realm, k.Browser(BASE), id_token_hint=tok["id_token"], post_logout_redirect_uri=lain[0], state=state)
    sesi = ADMIN.get(f"{realm}/users/{user.id}/sessions")
    periksa(_logout_ditolak(r, lain[0]) and len(sesi) == 1,
            f"[{realm}] logout dengan id_token_hint sah dan post_logout_redirect_uri lain ditolak, sesi tidak diakhiri",
            f"HTTP {r.status} sesi={len(sesi)}")
    r = _logout(realm, k.Browser(BASE), id_token_hint=tok["id_token"], post_logout_redirect_uri=tujuan, state=state)
    periksa(r.status in (302, 303) and r.location == f"{tujuan}?state={state}",
            f"[{realm}] logout dengan id_token_hint dan post_logout_redirect_uri terdaftar kembali ke aplikasi", f"HTTP {r.status} {r.location}")
    sesi = ADMIN.get(f"{realm}/users/{user.id}/sessions")
    rr = segarkan(realm, tok["refresh_token"])
    periksa(not sesi and rr.status == 400 and (rr.json() or {}).get("error") == "invalid_grant",
            f"[{realm}] sesudah logout aplikasi sesi berakhir dan token penyegar ditolak", f"sesi={len(sesi)} HTTP {rr.status}")


def cek_mfa_dan_token(realm):
    print(f"== [{realm}] MFA wajib, kode pemulihan, token")
    user = UserUji(realm, "mfa")
    tok = login_mfa_lengkap(realm, user)
    if tok is None:
        return None
    cek_klaim_token(realm, tok)
    cek_audiens_token(realm, tok, "Authorization Code + PKCE")
    # Rotasi token penyegar: token lama ditolak setelah dipakai sekali.
    r1 = segarkan(realm, tok["refresh_token"])
    r2 = segarkan(realm, tok["refresh_token"])
    if r1.status == 200:
        cek_audiens_token(realm, r1.json(), "token penyegar")
    periksa(r1.status == 200 and r2.status == 400 and (r2.json() or {}).get("error") == "invalid_grant",
            f"[{realm}] token penyegar sekali pakai (Revoke Refresh Token)", f"{r1.status}/{r2.status}")
    # Login berikutnya: password saja tidak cukup.
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, user.email, user.password)
    if realm in REALM_WA:
        # TD-204 dibalik (KEPUTUSAN-872, [USER] Telegram 2026-12-03 21:56 "B"): HR yang menyimpan kode pemulihan melihat
        # kode WhatsApp lebih dulu; kode pemulihan hanya lewat "Coba cara lain". Rincian di cek_urutan_faktor.
        p_ = k.Page(r.body)
        periksa(p_.form("kc-rs-wa-otp-form") is not None and p_.form("kc-select-try-another-way-form") is not None
                and p_.form("kc-recovery-code-login-form") is None and kode_dari(r, realm) is None,
                f"[{realm}] HR dengan kode pemulihan tersimpan: password benar berhenti di formulir kode WhatsApp dengan "
                f"'Coba cara lain', bukan formulir kode pemulihan, tanpa kode otorisasi (TD-204)", f"formulir: {[f_['id'] for f_ in p_.forms]}")
    else:
        periksa(kode_dari(r, realm) is None and k.Page(r.body).form(FORM_F2[realm]) is not None,
                f"[{realm}] login dengan faktor kedua terdaftar: password benar berhenti di formulir kode")
    r = kirim_f2(realm, b, r, kode_f2_salah(realm, user))
    periksa(kode_dari(r, realm) is None and k.Page(r.body).form(FORM_F2[realm]) is not None,
            f"[{realm}] kode faktor kedua salah tidak menerbitkan kode otorisasi")
    r = kirim_f2(realm, b, r, kode_f2_benar(realm, user))
    code = kode_dari(r, realm)
    periksa(code is not None, f"[{realm}] kode faktor kedua benar menerbitkan kode otorisasi")
    if code:
        if KLIEN[realm]["secret"]:
            t = tukar_kode(realm, code, verifier, tanpa_secret=True)
            periksa(t.status in (400, 401) and "access_token" not in (t.json() or {}), f"[{realm}] klien rahasia: penukaran kode tanpa secret ditolak", f"HTTP {t.status}")
        else:
            t = tukar_kode(realm, code, "x" * 50)
            periksa(t.status == 400 and (t.json() or {}).get("error") == "invalid_grant", f"[{realm}] code_verifier salah ditolak (PKCE)", f"HTTP {t.status}")
    return user


def buka_kode_pemulihan(realm, user):
    """Login password lalu 'pakai cara lain' sampai formulir kode pemulihan. Mengembalikan (browser, respons)
    atau (browser, None) bila jalur itu tidak ditawarkan."""
    flows = flow_exec(realm, "rs-browser-mfa")
    rc_exec = next(e["id"] for e in flows if e.get("providerId") == "auth-recovery-authn-code-form")
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, user.email, user.password)
    if realm in REALM_WA and k.Page(r.body).form("kc-rs-wa-otp-form") is None:
        return b, None  # TD-204: kode WhatsApp wajib halaman pertama; kode pemulihan hanya lewat "Coba cara lain"
    f = k.Page(r.body).form("kc-select-try-another-way-form")
    if not f:
        return b, None
    r = ikuti(b, b.open(f["action"], f["inputs"]))
    sel = [f_ for f_ in k.Page(r.body).forms if f_["id"] == "kc-select-credential-form" and f_["inputs"].get("authenticationExecution") == rc_exec]
    if not sel:
        return b, None
    r = ikuti(b, b.open(sel[0]["action"], sel[0]["inputs"]))
    return b, r


def cek_kode_pemulihan(realm, user):
    print(f"== [{realm}] masuk dengan kode pemulihan")
    pilih_kode_pemulihan = lambda: buka_kode_pemulihan(realm, user)  # noqa: E731

    b, r = pilih_kode_pemulihan()
    f = k.Page(r.body).form("kc-recovery-code-login-form") if r is not None else None
    periksa(f is not None, f"[{realm}] 'coba cara lain' menawarkan kode pemulihan")
    if not f:
        return
    pertama = user.recovery[0]
    time.sleep(JEDA)
    r = ikuti(b, b.open(f["action"], dict(f["inputs"], recoveryCodeInput=pertama)))
    periksa(kode_dari(r, realm) is not None, f"[{realm}] kode pemulihan pertama menerbitkan kode otorisasi")
    b, r = pilih_kode_pemulihan()
    f = k.Page(r.body).form("kc-recovery-code-login-form") if r is not None else None
    if f:
        time.sleep(JEDA)
        r = ikuti(b, b.open(f["action"], dict(f["inputs"], recoveryCodeInput=pertama)))
    periksa(f is not None and kode_dari(r, realm) is None, f"[{realm}] kode pemulihan yang sudah dipakai ditolak")


# ------------------------------------------------------------------------- MFA pasien (F1-T72, F1-T55)


def user_mfa(realm, tag):
    """User baru yang sudah menyelesaikan pendaftaran TOTP dan menyimpan kode pemulihan."""
    user = UserUji(realm, tag)
    return user if login_mfa_lengkap(realm, user) is not None else None


def percobaan_gagal(realm, user_id):
    return ADMIN.get(f"{realm}/attack-detection/brute-force/users/{user_id}")


def galat_event(realm, user_id):
    """Daftar `error` event LOGIN_ERROR milik user (Admin REST)."""
    ev = ADMIN.get(f"{realm}/events?type=LOGIN_ERROR&user={user_id}&max=100") or []
    return [e.get("error") for e in ev]


def cek_otp_dan_kode_pemulihan_salah_dikunci(realm):
    """US-103 AC3 untuk faktor kedua (F1-T72, `[SRC-273]`) dan E-02 (F1-T55): OTP salah dan kode pemulihan salah
    dihitung penguncian; saat terkunci OTP benar pun tidak menerbitkan kode otorisasi."""
    print(f"== [{realm}] OTP dan kode pemulihan salah dihitung penguncian, E-02")
    u = None if realm in REALM_WA else user_mfa(realm, "otpkunci")
    if realm in REALM_WA:
        print(f"  INFO [{realm}] kode WhatsApp salah dikunci: cek_wa_otp butir 4 (satu sesi; batas relay 5 kirim/akun/15 menit)")
    elif u is None:
        return
    for _ in range(5 if u is not None else 0):
        b, _, r = mulai(realm)
        r = kirim_password(b, r, u.email, u.password)
        r = kirim_otp(b, r, u.kode_salah())
    if u is not None:
        bf = percobaan_gagal(realm, u.id)
        periksa(bf.get("disabled") is True and bf.get("numFailures") == 5, f"[{realm}] 5 OTP salah (password benar) mengunci akun", str(bf))
        b, verifier, r = mulai(realm)
        r = kirim_password(b, r, u.email, u.password)
        teks = pesan_galat(r)
        periksa(kode_dari(r, realm) is None and k.Page(r.body).form("kc-otp-login-form") is None and teks == PESAN_SERAGAM,
                f"[{realm}] akun terkunci karena OTP: password benar tidak menuju formulir OTP, pesan seragam", repr(teks))
        errs = galat_event(realm, u.id)
        periksa("user_temporarily_disabled" in errs and errs.count("invalid_user_credentials") >= 5,
                f"[{realm}] E-02 tercatat: LOGIN_ERROR invalid_user_credentials dari OTP salah dan user_temporarily_disabled saat terkunci", str(errs[:8]))

    v = user_mfa(realm, "rckunci")
    if v is None:
        return
    for _ in range(5):
        b, r = buka_kode_pemulihan(realm, v)
        f = k.Page(r.body).form("kc-recovery-code-login-form") if r is not None else None
        if not f:
            periksa(False, f"[{realm}] formulir kode pemulihan tersedia untuk uji penguncian")
            return
        time.sleep(JEDA)
        ikuti(b, b.open(f["action"], dict(f["inputs"], recoveryCodeInput="ZZZZZZZZZZZZ")))
    bf = percobaan_gagal(realm, v.id)
    periksa(bf.get("disabled") is True and bf.get("numFailures") == 5, f"[{realm}] 5 kode pemulihan salah mengunci akun", str(bf))
    b, r = buka_kode_pemulihan(realm, v)
    periksa(r is None or k.Page(r.body).form("kc-recovery-code-login-form") is None,
            f"[{realm}] akun terkunci karena kode pemulihan: formulir kode pemulihan tidak tersedia walau password benar")


def cek_batal_pendaftaran_totp(realm):
    """US-101 AC5, US-103 AC1b (F1-T72): akun yang meninggalkan pendaftaran TOTP atau kode pemulihan tidak masuk."""
    print(f"== [{realm}] membatalkan pendaftaran TOTP atau kode pemulihan tidak memberi akses")
    u = UserUji(realm, "batal")
    b, _, r = mulai(realm)
    r = kirim_password(b, r, u.email, u.password)
    periksa(k.Page(r.body).form("kc-totp-settings-form") is not None, f"[{realm}] login pertama berhenti di pendaftaran TOTP")
    f = k.Page(r.body).form("kc-totp-settings-form")
    time.sleep(JEDA)
    r2 = ikuti(b, b.open(f["action"], dict(f["inputs"], totp="000000", userLabel="uji")))
    periksa(kode_dari(r2, realm) is None and k.Page(r2.body).form("kc-totp-settings-form") is not None,
            f"[{realm}] kode TOTP salah saat pendaftaran tidak menyelesaikan login")
    _, _, r3 = mulai(realm, browser=b)
    periksa(kode_dari(r3, realm) is None, f"[{realm}] permintaan otorisasi baru di peramban yang sama tidak langsung menerbitkan kode")
    b2, _, r4 = mulai(realm)
    r4 = kirim_password(b2, r4, u.email, u.password)
    periksa(kode_dari(r4, realm) is None and k.Page(r4.body).form("kc-totp-settings-form") is not None,
            f"[{realm}] login ulang setelah meninggalkan pendaftaran TOTP kembali ke pendaftaran TOTP, tanpa kode otorisasi")
    ada_otp = [c for c in ADMIN.get(f"{realm}/users/{u.id}/credentials") if c["type"] == "otp"]
    periksa(not ada_otp, f"[{realm}] tidak ada kredensial OTP tersimpan setelah pendaftaran ditinggalkan")

    # TOTP terdaftar, kode pemulihan ditinggalkan: login berikutnya OTP lalu kode pemulihan wajib lagi.
    r5 = daftar_mfa(b2, r4, u)
    periksa(k.Page(r5.body).form("kc-recovery-codes-settings-form") is not None, f"[{realm}] setelah TOTP, halaman kode pemulihan muncul")
    b3, _, r6 = mulai(realm)
    r6 = kirim_password(b3, r6, u.email, u.password)
    r6 = kirim_otp(b3, r6, u.otp())
    periksa(kode_dari(r6, realm) is None and k.Page(r6.body).form("kc-recovery-codes-settings-form") is not None,
            f"[{realm}] kode pemulihan ditinggalkan: setelah OTP benar, kode pemulihan masih wajib dan tidak ada kode otorisasi (KEPUTUSAN-203)")


def cek_klaim_token(realm, token):
    """F1-T72: klaim tingkat autentikasi pada token akses (hasil dicetak untuk reviewer keamanan)."""
    import base64
    bagian = token["access_token"].split(".")[1]
    klaim = json.loads(base64.urlsafe_b64decode(bagian + "=" * (-len(bagian) % 4)))
    print(f"  INFO [{realm}] klaim token akses setelah password+OTP: acr={klaim.get('acr')!r}, amr={klaim.get('amr')!r}, "
          f"auth_time={'ada' if 'auth_time' in klaim else 'tidak ada'}; kunci klaim={sorted(klaim)}")


def _klaim(jwt):
    import base64
    bagian = jwt.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(bagian + "=" * (-len(bagian) % 4)))


def cek_audiens_token(realm, token, asal):
    """TD-176 (ADR-011 butir 8): token akses klien login realm memuat tepat audiens API backend realm itu, bukan
    audiens API realm lain; ID token tidak memuat audiens API. Penolakan backend atas token tanpa/beda audiens
    diuji di crates/authn/tests/authn_token_validation.rs dan apps/rs-backend/tests/profile_identity_http.rs.
    Isi token tidak pernah dicetak."""
    want = AUDIENS_API[realm]
    kl = KLIEN[realm]["client_id"]
    akses = _klaim(token["access_token"])
    aud = akses.get("aud")
    aud = [aud] if isinstance(aud, str) else (aud or [])
    lain = sorted(set(AUDIENS_API.values()) - {want})
    periksa(aud == [want] and akses.get("azp") == kl,
            f"[{realm}] token akses {kl} ({asal}): aud tepat [{want}], azp {kl}", f"aud={aud}, azp={akses.get('azp')!r}")
    periksa(not set(aud) & set(lain), f"[{realm}] token akses {kl} ({asal}): tanpa audiens API realm lain {lain}", f"aud={aud}")
    if token.get("id_token"):
        idt = _klaim(token["id_token"]).get("aud")
        idt = [idt] if isinstance(idt, str) else (idt or [])
        periksa(want not in idt, f"[{realm}] ID token {kl} ({asal}): tanpa audiens {want} (mapper hanya access token)", f"aud={idt}")


def cek_argon2_dan_kebijakan(realm):
    print(f"== [{realm}] Argon2 dan kebijakan password")
    user = UserUji(realm, "hash")
    cred = next(c for c in ADMIN.get(f"{realm}/users/{user.id}/credentials") if c["type"] == "password")
    data = json.loads(cred.get("credentialData") or "{}")
    ap = data.get("additionalParameters") or {}
    periksa(data.get("algorithm") == "argon2" and data.get("hashIterations") == 2 and ap.get("memory") == ["19456"] and ap.get("parallelism") == ["1"]
            and ap.get("type") == ["id"],
            f"[{realm}] hash password Argon2id 19456 KB / 2 iterasi / paralelisme 1 (ADR-011 butir 4)",
            str({"algorithm": data.get("algorithm"), "iterations": data.get("hashIterations"), **{x: ap.get(x) for x in ("memory", "parallelism", "type")}}))
    for nilai, alasan in (("Ab-1234", "7 karakter"), ("A" * 129, "129 karakter"), (user.email, "sama dengan email")):
        r = ADMIN.call("PUT", f"{realm}/users/{user.id}/reset-password", {"type": "password", "value": nilai, "temporary": False})
        periksa(r.status == 400, f"[{realm}] password {alasan} ditolak kebijakan", f"HTTP {r.status}")
    r = ADMIN.call("PUT", f"{realm}/users/{user.id}/reset-password", {"type": "password", "value": "x" * 128, "temporary": False})
    periksa(r.status == 204, f"[{realm}] password 128 karakter diterima", f"HTTP {r.status}")


def pesan_galat(r):
    """Teks galat halaman login. Tema bawaan menaruhnya di elemen berkelas `kc-feedback-text`
    (galat isian untuk password salah, banner untuk akun nonaktif)."""
    found = re.findall(r'class="[^"]*\bkc-feedback-text\b[^"]*"[^>]*>([^<]*)<', r.body)
    teks = [re.sub(r"\s+", " ", k.unescape(t)).strip() for t in found]
    teks = [t for t in teks if t]
    return teks[0] if len(teks) == 1 else (teks or None)


def cek_penguncian_dan_pesan(realm):
    print(f"== [{realm}] penguncian 5 gagal dan pesan seragam")
    korban = UserUji(realm, "kunci")
    pesan = {}
    status = {}
    halaman = {}
    for i in range(5):
        b, _, r = mulai(realm)
        r = kirim_password(b, r, korban.email, "Salah-" + secrets.token_hex(6))
        if i == 0:
            pesan["password salah"] = pesan_galat(r)
            status["password salah"] = r.status
            halaman["password salah"] = r
    bf = ADMIN.get(f"{realm}/attack-detection/brute-force/users/{korban.id}")
    periksa(bf.get("disabled") is True and bf.get("numFailures") == 5, f"[{realm}] setelah 5 gagal akun terkunci sementara (attack detection)", str(bf))
    b, _, r = mulai(realm)
    r = kirim_password(b, r, korban.email, korban.password)
    pesan["terkunci, password benar"] = pesan_galat(r)
    status["terkunci, password benar"] = r.status
    halaman["terkunci, password benar"] = r
    periksa(kode_dari(r, realm) is None and k.Page(r.body).form("kc-otp-login-form") is None and k.Page(r.body).form("kc-totp-settings-form") is None,
            f"[{realm}] akun terkunci: password benar tidak melanjutkan login")
    bf2 = ADMIN.get(f"{realm}/attack-detection/brute-force/users/{korban.id}")
    periksa(bf2.get("numFailures") == 5, f"[{realm}] percobaan selama terkunci tidak menambah hitungan", str(bf2.get("numFailures")))

    b, _, r = mulai(realm)
    r = kirim_password(b, r, f"t31-tidak-ada-{secrets.token_hex(4)}@uji.invalid", "Apa-saja-12345")
    pesan["akun tidak ada"] = pesan_galat(r)
    status["akun tidak ada"] = r.status
    halaman["akun tidak ada"] = r

    nonaktif = UserUji(realm, "nonaktif")
    ADMIN.call("PUT", f"{realm}/users/{nonaktif.id}", {"enabled": False})
    b, _, r = mulai(realm)
    r = kirim_password(b, r, nonaktif.email, nonaktif.password)
    pesan["akun nonaktif, password benar"] = pesan_galat(r)
    status["akun nonaktif, password benar"] = r.status
    halaman["akun nonaktif, password benar"] = r

    periksa(all(v == PESAN_SERAGAM for v in pesan.values()), f"[{realm}] pesan login gagal identik kata per kata untuk 4 kondisi (US-103 AC2)",
            "; ".join(f"{a}={b_!r}" for a, b_ in pesan.items()))
    periksa(len(set(status.values())) == 1, f"[{realm}] kode HTTP halaman login gagal sama untuk 4 kondisi", str(status))
    cek_dom_seragam(realm, halaman)


# ------------------------------------------------------------------------------------- tema login (F1-T35)

TEMA = "ruang-sehat"
# Tema login per realm (CR-044, CR-048 B48-T3, CR-055 paket 2): semua realm memakai tema turunan ruang-sehat; korporat
# dan pasien dengan halaman kode WhatsApp, admin dengan tampilan Back Office arah 4 hijau (tetap TOTP, TD-450).
# nakes memakai tema pasien: wireframe B01 "Tema login Keycloak yang sama dengan pasien" (EN-17).
TEMA_LOGIN = {"pasien": "ruang-sehat-pasien", "admin": "ruang-sehat-admin", "korporat": "ruang-sehat-korporat",
              "nakes": "ruang-sehat-pasien"}
# Tema email per realm (TD-81): korporat memakai tema email korporat (parent ruang-sehat) dengan teks HR; admin tetap
# tema email ruang-sehat (CR-055 paket 2 hanya mengubah tampilan login).
TEMA_EMAIL = dict(TEMA_LOGIN, admin=TEMA)
RAIZ = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
HOST_BASE = urllib.parse.urlsplit(BASE).netloc
CSP_BAWAAN = "frame-src 'self'; frame-ancestors 'self'; object-src 'none';"


def normalisasi(body):
    """Buang bagian yang memang berbeda per sesi/percobaan (nilai isian, URL bersesi, isi skrip, spasi);
    sisanya adalah struktur DOM dan teks yang harus identik untuk keempat kegagalan login."""
    b = re.sub(r"<script\b.*?</script>", "<script/>", body, flags=re.S | re.I)
    b = re.sub(r'\b(action|href)="[^"]*(?:session_code|tab_id|execution|client_data)[^"]*"', r'\1="#"', b)
    b = re.sub(r'(<input\b[^>]*?)\bvalue="[^"]*"', r'\1value=""', b)
    b = re.sub(r"\s+", " ", b)
    return re.sub(r">\s*<", ">\n<", b).strip()


def cek_dom_seragam(realm, halaman):
    """UP-73 opsi B, TD-16: DOM halaman login gagal identik untuk password salah, akun tidak ada, terkunci,
    dan nonaktif. Bukan hanya teks: banner vs galat isian pada tema bawaan membedakan status akun."""
    norm = {n: normalisasi(r.body) for n, r in halaman.items()}
    acuan_nama = "password salah"
    acuan = norm[acuan_nama]
    for nama, dom in norm.items():
        if nama == acuan_nama:
            continue
        sama = dom == acuan
        rincian = ""
        if not sama:
            rincian = "\n".join(list(difflib.unified_diff(acuan.splitlines(), dom.splitlines(), acuan_nama, nama, lineterm="", n=1))[:30])
        periksa(sama, f"[{realm}] DOM halaman login gagal '{nama}' identik dengan '{acuan_nama}' setelah normalisasi (TD-16)", rincian)
    for nama, r in halaman.items():
        b = r.body
        periksa(b.count('id="kc-login-error"') == 1 and 'role="alert"' in b and 'aria-invalid="true"' not in b
                and b.count("kc-feedback-text") == 1 and 'id="input-error-username"' not in b,
                f"[{realm}] '{nama}': satu blok galat role=alert, tanpa galat isian per-kolom")
        periksa('lang="id"' in b, f"[{realm}] '{nama}': halaman berbahasa Indonesia (lang=id)")
        if realm == "korporat":
            periksa(b.count('aria-describedby="kc-login-error"') == 2, f"[{realm}] '{nama}': galat terhubung ke isian email dan kata sandi lewat aria-describedby")


def url_luar(teks):
    """URL absolut ke host selain Keycloak sendiri. Namespace XML SVG bukan permintaan jaringan."""
    ketemu = []
    # Komentar JS baris penuh (mis. rujukan bugzilla di template.ftl bawaan) bukan permintaan jaringan.
    teks = re.sub(r"^[ \t]*//[^\n]*$", "", teks, flags=re.M)
    for m in re.finditer(r"(?:https?:)?//([A-Za-z0-9.-]+\.[A-Za-z]{2,}|\d+\.\d+\.\d+\.\d+)(?::\d+)?([^\s\"'<>)]*)", teks):
        host = m.group(1)
        if host == "www.w3.org" and re.match(r"/(2000/svg|1999/xlink|1999/xhtml)", m.group(2)):
            continue
        penuh = m.group(0) if m.group(0).startswith("http") else "http:" + m.group(0)
        if urllib.parse.urlsplit(penuh).netloc == HOST_BASE:
            continue
        ketemu.append(m.group(0) + "  (konteks: " + teks[max(0, m.start() - 12):m.start()].strip() + ")")
    return ketemu


def rantai_tema(tema):
    """Tema login dan induk-induknya yang ada di repo (urutan pencarian sumber daya Keycloak)."""
    hasil = []
    while tema and tema not in hasil:
        p = os.path.join(RAIZ, "infra", "keycloak", "themes", tema, "login", "theme.properties")
        if not os.path.isfile(p):
            break
        hasil.append(tema)
        with open(p, encoding="utf-8") as fh:
            m = re.search(r"^\s*parent\s*=\s*(\S+)\s*$", fh.read(), flags=re.M)
        tema = m.group(1) if m else None
    return hasil


def sumber_tema(tema, rel):
    for t in rantai_tema(tema):
        p = os.path.join(RAIZ, "infra", "keycloak", "themes", t, "login", "resources", *rel.split("/"))
        if os.path.isfile(p):
            return p
    return None


# Aset tema repo yang wajib dirujuk ber-versi di halaman login per realm (selain yang ditemukan dari halaman).
ASET_BERVERSI_WAJIB = {
    # Tampilan Clean Care realm pasien/nakes (desain owner 2026-12-18): stylesheet, logo, dua bobot font, ikon melayang.
    "pasien": {"css/tokens.css", "css/ruang-sehat.css", "css/clean-care.css", "img/logo-mark.svg", "fonts/jakarta-400.ttf",
               "fonts/jakarta-800.ttf", "img/ikon-chat.svg", "img/ikon-vaksin.svg", "img/ikon-toko.svg", "img/ikon-mental.svg"},
    "nakes": {"css/tokens.css", "css/ruang-sehat.css", "css/clean-care.css", "img/logo-mark.svg", "fonts/jakarta-400.ttf",
              "fonts/jakarta-800.ttf", "img/ikon-chat.svg", "img/ikon-vaksin.svg", "img/ikon-toko.svg", "img/ikon-mental.svg"},
    "admin": {"css/tokens.css", "css/ruang-sehat.css", "css/backoffice.css", "js/rsKodeAngka.js", "img/logo.svg",
              "fonts/InstrumentSans-wght.woff2"},
    "korporat": {"css/tokens.css", "css/ruang-sehat.css", "css/korporat.css", "js/rsPasswordPressed.js", "js/rsKodeKotak.js",
                 "img/logo-putih.svg", "img/tim-hr.webp", "fonts/Alata-400.woff2", "fonts/InstrumentSans-wght.woff2"},
}


def cek_versi_aset(realm, halaman):
    """Penanda versi aset tema (kejadian demo 2026-12-09): segmen /resources/<versi>/ diturunkan dari versi Keycloak,
    bukan isi tema, dan sumber daya di-cache 30 hari. Setiap aset tema repo yang dirujuk halaman login (stylesheet,
    skrip, gambar) dan url() di CSS-nya wajib membawa ?v=<10 heksadesimal SHA-256 isi berkas repo>; URL itu tersaji 200
    dengan isi persis berkas repo (Keycloak mengabaikan query), dengan Cache-Control sama dengan URL tanpa query (cache
    tidak dilonggarkan). Aset bawaan Keycloak tanpa query. Pemeriksaan statis: web/scripts/keycloak-versi-aset.test.ts."""
    tema = TEMA_LOGIN[realm]
    antre = [urllib.parse.urljoin(BASE + "/", k.unescape(m.group(1)))
             for m in re.finditer(r'<(?:link|script|img)\b[^>]*?\b(?:href|src)="([^"]+)"', halaman)]
    dilihat, berversi = set(), set()
    while antre:
        a_abs = antre.pop(0)
        if a_abs in dilihat:
            continue
        dilihat.add(a_abs)
        sp = urllib.parse.urlsplit(a_abs)
        m = re.match(r"^/resources/[0-9a-z]{5}/login/([A-Za-z0-9_-]+)/(.+)$", sp.path)
        if sp.netloc != HOST_BASE or not m:
            continue
        rel = m.group(2)
        sumber = sumber_tema(m.group(1), rel)
        if sumber is None:
            periksa(sp.query == "", f"[{realm}] aset bawaan Keycloak {rel} tanpa penanda versi", sp.query)
            continue
        with open(sumber, "rb") as fh:
            isi_repo = fh.read()
        harapan = hashlib.sha256(isi_repo).hexdigest()[:10]
        periksa(m.group(1) == tema and sp.query == f"v={harapan}",
                f"[{realm}] {rel} dirujuk dari tema {tema} dengan penanda versi isi berkas (?v={harapan})", f"{m.group(1)} ?{sp.query}")
        st, hd, isi = k.ambil_mentah(a_abs)
        periksa(st == 200 and isi == isi_repo, f"[{realm}] {rel}?v= tersaji 200 dengan isi sama dengan berkas repo", f"HTTP {st}")
        st0, hd0, _ = k.ambil_mentah(urllib.parse.urlunsplit(sp._replace(query="")))
        cc, cc0 = hd.get("Cache-Control"), hd0.get("Cache-Control")
        periksa(st0 == 200 and cc and cc == cc0,
                f"[{realm}] {rel}: Cache-Control URL ber-versi sama dengan tanpa versi (tidak dilonggarkan)", f"{cc} / {cc0}")
        berversi.add(rel)
        if rel.endswith(".css"):
            for u in re.findall(r"url\(\s*['\"]?([^'\")]+)", isi.decode("utf-8", "replace")):
                if not u.startswith("data:"):
                    antre.append(urllib.parse.urljoin(a_abs, u))
    kurang = sorted(ASET_BERVERSI_WAJIB[realm] - berversi)
    periksa(not kurang, f"[{realm}] aset tema utama dirujuk ber-versi dari halaman login", ", ".join(kurang))


def cek_tema(realm):
    tema = TEMA_LOGIN[realm]
    print(f"== [{realm}] tema login {tema} (F1-T35, CR-044)")
    d = ADMIN.get(realm)
    periksa(d.get("loginTheme") == tema, f"[{realm}] realm memakai tema login {tema}", str(d.get("loginTheme")))
    periksa(d.get("internationalizationEnabled") is True and d.get("supportedLocales") == ["id"] and d.get("defaultLocale") == "id",
            f"[{realm}] satu bahasa: Indonesia (tanpa pemilih bahasa)")
    b, _, r = mulai(realm)
    halaman = r.body
    periksa(r.status == 200 and f"/login/{tema}/" in halaman and "css/ruang-sehat.css" in halaman,
            f"[{realm}] halaman login memuat sumber daya tema {tema} (bukan tema bawaan)", f"HTTP {r.status}")
    judul = "<title>Masuk HR (Member Area) \u2014 Ruang Sehat" if realm == "korporat" else "<title>Masuk ke Ruang Sehat"
    periksa('lang="id"' in halaman and judul in halaman and "login-select-toggle" not in halaman,
            f"[{realm}] halaman login berbahasa Indonesia, tanpa pemilih bahasa")
    if realm == "korporat":
        periksa("css/korporat.css" in halaman and "rs-korporat--masuk" in halaman,
                f"[{realm}] halaman login memuat css/korporat.css dan tata letak dua kolom (CR-044)")
    else:
        periksa("ruang-sehat-korporat" not in halaman and "korporat.css" not in halaman and "rs-masuk" not in halaman,
                f"[{realm}] tampilan realm ini tidak berubah: tidak memuat tema korporat (CR-044)")
    if realm == "admin":
        periksa("css/backoffice.css" in halaman and 'class="rs-bo-masuk"' in halaman,
                f"[{realm}] halaman login memuat css/backoffice.css dan tata letak Back Office arah 4 hijau (CR-055)")
    else:
        periksa("ruang-sehat-admin" not in halaman and "backoffice.css" not in halaman and "rs-bo-" not in halaman,
                f"[{realm}] tampilan realm ini tidak berubah: tidak memuat tema Back Office (CR-055)")
    # Realm pasien/nakes (tema Clean Care, desain owner 2026-12-18) menulis nama brand menyambung seperti aplikasi.
    nama_produk = "RuangSehat" if tema == "ruang-sehat-pasien" else "Ruang Sehat"
    periksa(nama_produk in (k.Page(halaman).text("kc-header-wrapper") or ""), f"[{realm}] kepala halaman memuat nama produk {nama_produk}")
    periksa("pf-v5-theme-dark" not in halaman and "prefers-color-scheme" not in halaman, f"[{realm}] mode gelap tidak aktif (rilis 1)")
    # CSP Keycloak tetap ketat: tema dan realm tidak melonggarkannya.
    csp = r.headers.get("Content-Security-Policy") or ""
    periksa(csp == CSP_BAWAAN, f"[{realm}] CSP halaman login tetap bawaan Keycloak (tanpa pelonggaran)", csp)
    halaman_luar = halaman
    if realm == "korporat":
        # Satu-satunya tautan keluar yang sah: "Daftarkan perusahaan" (navigasi, bukan sumber daya) ke web korporat dari konfigurasi.
        halaman_luar = re.sub(r'(<a id="kc-daftar-perusahaan" href=")[^"]*"', r'\1#"', halaman)
    luar = url_luar(halaman_luar)
    periksa(not luar, f"[{realm}] HTML halaman login tanpa URL ke domain luar", "; ".join(luar[:5]))
    # Tidak ada permintaan ke domain luar: setiap stylesheet/skrip/modul yang ditautkan dari halaman.
    aset = set()
    for m in re.finditer(r'<(?:link|script)\b[^>]*?\b(?:href|src)="([^"]+)"', halaman):
        aset.add(k.unescape(m.group(1)))
    for m in re.finditer(r'"rfc4648":\s*"([^"]+)"', halaman):
        aset.add(k.unescape(m.group(1)))
    periksa(len(aset) >= 3, f"[{realm}] aset halaman login terdaftar", str(len(aset)))
    for a in sorted(aset):
        a_abs = urllib.parse.urljoin(BASE + "/", a)
        nama = urllib.parse.urlsplit(a).path.rsplit("/", 1)[-1]
        if urllib.parse.urlsplit(a_abs).netloc != HOST_BASE:
            periksa(False, f"[{realm}] aset {a} berasal dari domain luar")
            continue
        ra = k.request("GET", a_abs)
        periksa(ra.status == 200, f"[{realm}] aset {nama} dapat diambil dari Keycloak", f"HTTP {ra.status}")
        l2 = url_luar(ra.body)
        periksa(not l2, f"[{realm}] aset {nama} tanpa URL ke domain luar", "; ".join(l2[:5]))
        if urllib.parse.urlsplit(a_abs).path.endswith(".css"):
            for u in re.findall(r"url\(\s*['\"]?([^'\")]+)", ra.body):
                if not u.startswith("data:"):
                    uabs = urllib.parse.urljoin(a_abs, u)
                    periksa(urllib.parse.urlsplit(uabs).netloc == HOST_BASE, f"[{realm}] url() di {nama} menuju Keycloak sendiri", uabs)
    # Token desain: tokens.css yang disajikan = web/packages/ui/src/tokens.css.
    css_tema = [a for a in aset if urllib.parse.urlsplit(a).path.endswith("/css/tokens.css")]
    if periksa(len(css_tema) == 1, f"[{realm}] tokens.css dimuat halaman login"):
        sajian = k.request("GET", urllib.parse.urljoin(BASE + "/", css_tema[0])).body
        with open(os.path.join(RAIZ, "web", "packages", "ui", "src", "tokens.css"), encoding="utf-8") as fh:
            sumber = fh.read()
        periksa(sajian == sumber, f"[{realm}] tokens.css tema identik dengan web/packages/ui/src/tokens.css (token desain)")
    # HTML halaman login tidak di-cache: URL aset ber-versi yang baru sampai ke peramban pada muat ulang berikutnya.
    periksa("no-store" in (r.headers.get("Cache-Control") or ""), f"[{realm}] HTML halaman login tidak di-cache (no-store)",
            str(r.headers.get("Cache-Control")))
    cek_versi_aset(realm, halaman)
    if realm == "korporat":
        cek_tema_korporat(realm, halaman)
    if realm == "admin":
        cek_tema_admin(realm, halaman)
    # Halaman Lupa password.
    m = re.search(r'href="([^"]*reset-credentials[^"]*)"', halaman)
    if periksa(m is not None, f"[{realm}] tautan Lupa password ada"):
        rr = b.open(k.unescape(m.group(1)))
        periksa(rr.status == 200 and "Lupa password" in rr.body and 'lang="id"' in rr.body and "Kirim" in rr.body,
                f"[{realm}] halaman Lupa password berbahasa Indonesia", f"HTTP {rr.status}")
        periksa(not url_luar(rr.body), f"[{realm}] halaman Lupa password tanpa URL ke domain luar", "; ".join(url_luar(rr.body)[:5]))
        if realm == "admin":
            periksa('class="rs-bo-masuk"' in rr.body and rr.body.count("data-watermark") == 1 and "Back Office" in rr.body,
                    f"[{realm}] halaman Lupa password memakai tata letak Back Office (pita, watermark, kartu)")


TEKS_DESAIN_KORPORAT = [
    # Teks persis dari desain user "korporat_login" (masuk_hr_member_area_ruang_sehat/code.html).
    "Portal HR", "Masuk ke Member Area HR",
    "Kelola program vaksinasi, medical check-up (MCU), dan pemeriksaan lab massal karyawan perusahaan Anda dalam satu portal terpadu.",
    "Katalog paket harga tetap tanpa proses penawaran", "Undang peserta via Excel / CSV & pantau kehadiran",
    "Privasi hasil pemeriksaan karyawan terjaga", "Masuk ke akun perusahaan",
    "Gunakan alamat email HR atau admin perusahaan yang sudah terverifikasi oleh tim Ruang Sehat.",
    "Email perusahaan", "Kata sandi", "Lupa kata sandi?", "Ingat perangkat ini", "Masuk ke Member Area",
    "Perusahaan belum terdaftar?", "Siapkan NIB, NPWP badan, dan surat kuasa direksi.", "Daftarkan perusahaan",
    "Demi keamanan, jangan pernah membagikan kata sandi atau kode OTP kepada siapa pun.",
]


def _luminans(hex6):
    c = [int(hex6[i:i + 2], 16) / 255 for i in (1, 3, 5)]
    c = [x / 12.92 if x <= 0.03928 else ((x + 0.055) / 1.055) ** 2.4 for x in c]
    return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]


def _rasio(a, b):
    la, lb = sorted((_luminans(a), _luminans(b)), reverse=True)
    return (la + 0.05) / (lb + 0.05)


# Pasangan warna halaman masuk korporat (nama variabel --k-* di korporat.css): teks >= 4.5:1, komponen non-teks >= 3:1
# (WCAG 1.4.3, 1.4.11). Rumus luminans relatif WCAG 2.x, sama dengan web/packages/ui/scripts/kontras.mjs.
KONTRAS_TEKS_KORPORAT = [
    ("on-surface", "surface-lowest"), ("on-surface-variant", "surface-lowest"), ("on-surface-variant", "surface-low"),
    ("outline", "surface-low"), ("primary", "surface-lowest"), ("on-primary", "primary"), ("on-primary", "primary-container"),
    ("primary-tint", "primary-container"), ("secondary", "primary-tint"), ("on-error-container", "error-container"),
    ("primary", "surface-variant"), ("on-surface", "surface-low"), ("on-surface", "primary-tint"),
]
# Isian kode berkotak (rs-kode.ftl): batas kotak outline/primary/error di atas surface-lowest, teks di atas primary-tint.
KONTRAS_NONTEKS_KORPORAT = [("outline", "surface-low"), ("primary", "surface-lowest"), ("outline", "surface-lowest"),
                            ("error", "surface-lowest"), ("primary", "primary-tint")]
# Batas isian dan kotak centang pada desain user memakai outline-variant (#BDC9C7): di bawah 3:1 terhadap latarnya.
# Desain diikuti apa adanya (aturan user); selisih dicatat sebagai TD-80 untuk keputusan user. Test ini GAGAL bila
# nilainya berubah tanpa pembaruan catatan.
KONTRAS_DIKETAHUI_KURANG_KORPORAT = [("outline-variant", "surface-low"), ("outline-variant", "surface-lowest")]


def cek_kontras_korporat(realm, isi_css):
    warna = dict(re.findall(r"--k-([a-z-]+):\s*(#[0-9a-fA-F]{6})", isi_css))
    for a, b in KONTRAS_TEKS_KORPORAT:
        r = _rasio(warna[a], warna[b])
        periksa(r >= 4.5, f"[{realm}] kontras teks {a} ({warna[a]}) pada {b} ({warna[b]}) >= 4.5:1", f"{r:.2f}")
    for a, b in KONTRAS_NONTEKS_KORPORAT:
        r = _rasio(warna[a], warna[b])
        periksa(r >= 3.0, f"[{realm}] kontras komponen {a} pada {b} >= 3:1", f"{r:.2f}")
    for a, b in KONTRAS_DIKETAHUI_KURANG_KORPORAT:
        r = _rasio(warna[a], warna[b])
        periksa(r < 3.0 and warna[a].lower() == "#bdc9c7",
                f"[{realm}] TD-80 tercatat: batas isian/kotak centang desain {a} pada {b} di bawah 3:1 (desain user diikuti apa adanya)", f"{r:.2f}")


def cek_tema_korporat(realm, halaman):
    """CR-044: halaman masuk HR mengikuti desain user: teks, isian, tautan daftar dari konfigurasi, aset lokal."""
    teks = k.unescape(halaman)
    for t in TEKS_DESAIN_KORPORAT:
        periksa(t in teks, f"[{realm}] teks desain ada di halaman masuk: {t[:50]}")
    periksa("Memeriksa akses" not in halaman and "cdn.tailwindcss.com" not in halaman and "fonts.googleapis.com" not in halaman,
            f"[{realm}] tanpa skrip demo mockup, Tailwind CDN, atau Google Fonts")
    p = k.Page(halaman)
    f = p.form("kc-form-login")
    periksa(f is not None and set(f["inputs"]) >= {"rememberMe", "credentialId"} and 'id="username"' in halaman and 'id="password"' in halaman
            and 'autocomplete="current-password"' in halaman and 'for="username"' in halaman and 'for="password"' in halaman,
            f"[{realm}] formulir masuk: isian email dan kata sandi berlabel, kotak 'Ingat perangkat ini' (name=rememberMe)")
    periksa('aria-pressed="false"' in halaman and "js/rsPasswordPressed.js" in halaman,
            f"[{realm}] tombol kata sandi punya aria-pressed (desain) dan skrip penyelaras dari origin Keycloak, bukan skrip sebaris")
    periksa('data-password-toggle' in halaman and 'aria-controls="password"' in halaman and 'aria-label="Tampilkan kata sandi"' in halaman,
            f"[{realm}] tombol tampil/sembunyikan kata sandi memakai modul bawaan Keycloak (tanpa skrip sendiri)")
    periksa("aria-describedby" not in halaman, f"[{realm}] halaman bersih tanpa aria-describedby galat")
    # Tautan Lupa kata sandi = reset credentials Keycloak.
    periksa(any(i == "kc-forgot-password" and "reset-credentials" in (h or "") for i, h in p.links), f"[{realm}] 'Lupa kata sandi?' menuju alur reset credentials Keycloak")
    # Tautan Daftarkan perusahaan: URL dari konfigurasi lingkungan, bukan kode.
    asal = urllib.parse.urlsplit(KLIEN[realm]["redirect"])
    harap = os.environ.get("RS_KC_KORPORAT_DAFTAR_URL") or f"{asal.scheme}://{asal.netloc}/daftar"
    daftar = [h for i, h in p.links if i == "kc-daftar-perusahaan"]
    periksa(daftar == [harap], f"[{realm}] 'Daftarkan perusahaan' menuju halaman /daftar web korporat dari konfigurasi", f"{daftar} != {harap}")
    if daftar:
        hp = urllib.parse.urlsplit(daftar[0])
        periksa(hp.scheme == "https" or (hp.scheme == "http" and hp.hostname in ("127.0.0.1", "localhost")),
                f"[{realm}] URL 'Daftarkan perusahaan' https:// (http hanya untuk loopback lokal/CI; staging/production wajib https)", daftar[0])
    periksa('target="_blank" rel="noopener noreferrer"' in halaman, f"[{realm}] tautan daftar membuka tab baru dengan rel=noopener noreferrer (desain)")
    isi = open(os.path.join(RAIZ, "infra", "keycloak", "themes", "ruang-sehat-korporat", "login", "login.ftl"), encoding="utf-8").read()
    periksa(not re.search(r"https?://(?!www\.w3\.org|127\.0\.0\.1|localhost)[A-Za-z0-9]", isi),
            f"[{realm}] login.ftl tanpa host tertulis selain loopback pada penjaga skema (URL daftar dari konfigurasi)")
    # Aset lokal: font, foto, logo, ikon manfaat disajikan Keycloak.
    gambar = sorted({k.unescape(m.group(1)) for m in re.finditer(r'<img\b[^>]*?\bsrc="([^"]+)"', halaman)})
    periksa(len(gambar) >= 5, f"[{realm}] logo, foto, dan tiga ikon manfaat sebagai gambar lokal", str(gambar))
    for g in gambar:
        rg = k.request("GET", urllib.parse.urljoin(BASE + "/", g))
        periksa(urllib.parse.urlsplit(urllib.parse.urljoin(BASE + "/", g)).netloc == HOST_BASE and rg.status == 200,
                f"[{realm}] gambar {g.rsplit('/', 1)[-1]} disajikan Keycloak sendiri", f"HTTP {rg.status}")
    css = [k.unescape(m.group(1)) for m in re.finditer(r'href="([^"]*/css/korporat\.css(?:\?v=[0-9a-f]{10})?)"', halaman)]
    if periksa(len(css) == 1, f"[{realm}] korporat.css dimuat"):
        css_url = urllib.parse.urljoin(BASE + "/", css[0])
        isi_css = k.request("GET", css_url).body
        fonts = re.findall(r'url\(\s*["\']?(\.\./fonts/[^"\')?]+)', isi_css)
        periksa(sorted(fonts) == ["../fonts/Alata-400.woff2", "../fonts/InstrumentSans-wght.woff2"],
                f"[{realm}] font Instrument Sans dan Alata hanya dari ../fonts (lokal)", str(fonts))
        for ft in fonts:
            rf = k.request("GET", urllib.parse.urljoin(css_url, ft))
            periksa(rf.status == 200 and len(rf.body) > 10000, f"[{realm}] font {ft.rsplit('/', 1)[-1]} dapat diambil", f"HTTP {rf.status}")
        periksa("@import" not in isi_css and "http" not in re.sub(r"http://www\.w3\.org/2000/svg", "", isi_css),
                f"[{realm}] korporat.css tanpa @import atau URL luar")
        cek_kontras_korporat(realm, isi_css)


TEKS_DESAIN_ADMIN = [
    # Teks rancangan arah 4 hijau layar #masuk (docs/design/backoffice-2026-12/arah-4-hijau/arah-4-hijau.html); teks
    # langkah 1 dari mockup putaran yang sama (arah-1/arah-3), karena arah 4 hijau hanya menggambar langkah 2.
    "Ruang Sehat", "Back Office", "Khusus staf internal", "Back Office · Staf internal", "Password", "Kode autentikator",
    "Masuk staf internal", "Gunakan email kantor dan password Anda.", "Email kantor", "Lupa password?", "Lanjut",
    "Jangan pernah membagikan password atau kode autentikator, termasuk kepada sesama staf. Setiap masuk tercatat di audit log.",
    "HR perusahaan? Halaman ini bukan untuk Anda.", "Member Area HR", "memakai halaman masuk tersendiri.",
]
TEKS_DESAIN_ADMIN_KODE = [
    "Masukkan kode autentikator",
    "Buka aplikasi autentikator di ponsel Anda, lalu ketik 6 digit kode untuk Ruang Sehat Back Office.", "Kode 6 digit",
    "Kode berganti setiap 30 detik. Jangan pernah membagikan password atau kode, termasuk kepada sesama staf. Setiap masuk tercatat di audit log.",
    "Ganti",
]
# Pasangan warna halaman masuk Back Office (token tokens.css yang disajikan): teks >= 4.5:1, komponen non-teks >= 3:1
# (WCAG 1.4.3, 1.4.11). Lapisan semi-transparan (pendar, watermark putih) diperiksa web/packages/ui/scripts/kontras.mjs
# (P1, P2, P4) karena berupa komposit.
KONTRAS_TEKS_ADMIN = [
    ("text-primary", "bg-surface"), ("text-secondary", "bg-surface"), ("primary-strong", "bg-surface"),
    ("on-primary", "primary"), ("on-primary", "primary-strong"), ("bo4h-zamrud", "bo4h-zamrud-bg"),
    ("bo4h-pita", "bo4h-limau"), ("text-primary", "bo4h-kanvas"), ("text-secondary", "bo4h-kanvas"),
    ("primary-strong", "bo4h-kanvas"), ("text-primary", "danger-bg"), ("on-primary", "bo4h-zamrud"),
    ("text-primary", "bg-neutral"), ("on-primary", "bo4h-pita"), ("on-primary", "bo4h-pita-2"), ("on-primary", "bo4h-pita-3"),
    ("bo4h-redup", "bo4h-pita"), ("bo4h-redup", "bo4h-pita-2"), ("bo4h-redup", "bo4h-pita-3"),
]
# Batas isian dan kotak kode (border-control), kotak aktif (primary-strong), kotak galat (danger) di atas putih.
KONTRAS_NONTEKS_ADMIN = [("border-control", "bg-surface"), ("primary-strong", "bg-surface"), ("danger", "bg-surface"),
                         ("bo4h-zamrud", "bo4h-zamrud-bg")]


def cek_kontras_admin(realm, tokens):
    warna = dict(re.findall(r"--c-([a-z0-9-]+):\s*(#[0-9a-fA-F]{6})", tokens))
    for a, b in KONTRAS_TEKS_ADMIN:
        if periksa(a in warna and b in warna, f"[{realm}] token kontras {a} dan {b} ada di tokens.css"):
            r = _rasio(warna[a], warna[b])
            periksa(r >= 4.5, f"[{realm}] kontras teks {a} ({warna[a]}) pada {b} ({warna[b]}) >= 4.5:1", f"{r:.2f}")
    for a, b in KONTRAS_NONTEKS_ADMIN:
        if periksa(a in warna and b in warna, f"[{realm}] token kontras {a} dan {b} ada di tokens.css"):
            r = _rasio(warna[a], warna[b])
            periksa(r >= 3.0, f"[{realm}] kontras komponen {a} pada {b} >= 3:1", f"{r:.2f}")


def cek_tema_admin(realm, halaman):
    """CR-055 paket 2: halaman masuk Back Office arah 4 hijau: teks rancangan, satu watermark logo, aset lokal, kontras."""
    teks = k.unescape(halaman)
    for t in TEKS_DESAIN_ADMIN:
        periksa(t in teks, f"[{realm}] teks rancangan ada di halaman masuk: {t[:50]}")
    p = k.Page(halaman)
    f = p.form("kc-form-login")
    periksa(f is not None and "credentialId" in f["inputs"] and 'id="username"' in halaman and 'name="username"' in halaman
            and 'id="password"' in halaman and 'name="password"' in halaman and 'autocomplete="current-password"' in halaman
            and 'for="username"' in halaman and 'for="password"' in halaman and 'id="kc-login"' in halaman,
            f"[{realm}] formulir masuk: kontrak isian bawaan (username, password, credentialId, kc-login) dan label")
    periksa('aria-current="step"' in halaman and halaman.count("rs-bo-langkah__butir--kini") == 1,
            f"[{realm}] penanda langkah: langkah 1 (password) aktif")
    periksa(halaman.count("data-watermark") == 1
            and re.search(r'<div class="rs-watermark rs-watermark--gelap" aria-hidden="true" data-watermark="">', halaman) is not None,
            f"[{realm}] tepat satu watermark logo, dekoratif (aria-hidden)")
    periksa('data-password-toggle' in halaman and 'aria-controls="password"' in halaman and 'aria-label="Tampilkan password"' in halaman,
            f"[{realm}] tombol tampil/sembunyikan password memakai modul bawaan Keycloak (tanpa skrip sendiri)")
    periksa(not re.search(r"\bon[a-z]+=", halaman.split("</head>", 1)[-1]) and "javascript:" not in halaman,
            f"[{realm}] badan halaman masuk tanpa penangan event sebaris dan tanpa tautan javascript:")
    periksa("aria-describedby" not in halaman, f"[{realm}] halaman bersih tanpa aria-describedby galat")
    periksa(any(i == "kc-forgot-password" and "reset-credentials" in (h or "") for i, h in p.links),
            f"[{realm}] 'Lupa password?' menuju alur reset credentials Keycloak")
    gambar = sorted({k.unescape(m.group(1)) for m in re.finditer(r'<img\b[^>]*?\bsrc="([^"]+)"', halaman)})
    periksa(len(gambar) == 1 and urllib.parse.urlsplit(gambar[0]).path.endswith("/img/logo.svg"), f"[{realm}] logo sebagai gambar lokal", str(gambar))
    for g_ in gambar:
        rg = k.request("GET", urllib.parse.urljoin(BASE + "/", g_))
        periksa(urllib.parse.urlsplit(urllib.parse.urljoin(BASE + "/", g_)).netloc == HOST_BASE and rg.status == 200,
                f"[{realm}] gambar {g_.rsplit('/', 1)[-1]} disajikan Keycloak sendiri", f"HTTP {rg.status}")
    css = [k.unescape(m.group(1)) for m in re.finditer(r'href="([^"]*/css/backoffice\.css(?:\?v=[0-9a-f]{10})?)"', halaman)]
    if periksa(len(css) == 1, f"[{realm}] backoffice.css dimuat"):
        css_url = urllib.parse.urljoin(BASE + "/", css[0])
        isi_css = k.request("GET", css_url).body
        fonts = re.findall(r'url\(\s*["\']?(\.\./fonts/[^"\')?]+)', isi_css)
        periksa(fonts == ["../fonts/InstrumentSans-wght.woff2"], f"[{realm}] font Instrument Sans hanya dari ../fonts (lokal)", str(fonts))
        for ft in fonts:
            rf = k.request("GET", urllib.parse.urljoin(css_url, ft))
            periksa(rf.status == 200 and len(rf.body) > 10000, f"[{realm}] font {ft.rsplit('/', 1)[-1]} dapat diambil", f"HTTP {rf.status}")
        periksa("@import" not in isi_css and "http" not in re.sub(r"http://www\.w3\.org/2000/svg", "", isi_css),
                f"[{realm}] backoffice.css tanpa @import atau URL luar")
        periksa("var(--bo4h-wm-gelap)" in isi_css and "var(--bo4h-pendar)" in isi_css and "var(--bo4h-pendar-daun)" in isi_css,
                f"[{realm}] pendar dan watermark memakai token yang diperiksa kontras.mjs (P1, P2, P4)")
    tok = [k.unescape(m.group(1)) for m in re.finditer(r'href="([^"]*/css/tokens\.css(?:\?v=[0-9a-f]{10})?)"', halaman)]
    if periksa(len(tok) == 1, f"[{realm}] tokens.css untuk pemeriksaan kontras"):
        cek_kontras_admin(realm, k.request("GET", urllib.parse.urljoin(BASE + "/", tok[0])).body)


def panjang_kode_admin():
    with open(os.path.join(RAIZ, "infra", "keycloak", "themes", "ruang-sehat-admin", "login", "theme.properties"), encoding="utf-8") as fh:
        m = re.search(r"^rsKodePanjang=(\d+)\s*$", fh.read(), flags=re.M)
    return int(m.group(1)) if m else None


def cek_kode_kotak_admin(realm, body, galat, nama):
    """Isian kode autentikator berkotak (CR-055 paket 2, pola KEPUTUSAN-1582): satu isian otp sungguhan (angka,
    one-time-code), kotak dekoratif aria-hidden sejumlah digit kebijakan OTP realm, skrip dari origin Keycloak."""
    n = panjang_kode_admin()
    digit = ADMIN.get(realm).get("otpPolicyDigits")
    isian = re.findall(r"<input\b[^>]*\bname=\"otp\"[^>]*>", body or "")
    periksa(n == digit and len(isian) == 1 and 'id="otp"' in isian[0] and 'autocomplete="one-time-code"' in isian[0]
            and f'maxlength="{n}"' in isian[0] and 'inputmode="numeric"' in isian[0],
            f"[{realm}] {nama}: satu isian otp angka (one-time-code, maxlength = otpPolicyDigits {digit})", str(isian)[:300])
    kotak = re.search(r'<div class="rs-kode__kotak" aria-hidden="true">(.*?)</div>', body or "", flags=re.S)
    periksa(kotak is not None and kotak.group(1).count('class="rs-kode__sel"') == n and f'data-rs-kode="{n}"' in body
            and "js/rsKodeAngka.js" in body and 'for="otp"' in body,
            f"[{realm}] {nama}: {n} kotak aria-hidden, label terhubung, dan skrip rsKodeAngka.js dari origin Keycloak")
    if galat:
        periksa(len(isian) == 1 and 'aria-invalid="true"' in isian[0] and 'aria-describedby="input-error-otp-code"' in isian[0]
                and "rs-kode--galat" in (body or "") and 'id="input-error-otp-code"' in (body or ""),
                f"[{realm}] {nama}: isian ditandai aria-invalid, terhubung ke pesan galat, dan kotak bergaya galat")
    else:
        periksa(not any("aria-invalid" in i for i in isian) and "rs-kode--galat" not in (body or ""),
                f"[{realm}] {nama}: tanpa tanda galat sebelum kode dikirim")


def cek_halaman_mfa_tema(realm):
    """Tema di halaman OTP, kode pemulihan, dan pendaftaran TOTP: berbahasa Indonesia dan tanpa domain luar.
    Memakai user baru supaya tidak mengganggu skenario lain."""
    print(f"== [{realm}] tema: pendaftaran TOTP, kode pemulihan, OTP")
    user = UserUji(realm, "tema")
    b, _, r = mulai(realm)
    r = kirim_password(b, r, user.email, user.password)
    periksa(k.Page(r.body).form("kc-totp-settings-form") is not None and "Siapkan aplikasi autentikator" in r.body and 'lang="id"' in r.body,
            f"[{realm}] halaman pendaftaran TOTP bertema dan berbahasa Indonesia")
    periksa(not url_luar(r.body), f"[{realm}] halaman pendaftaran TOTP tanpa URL ke domain luar", "; ".join(url_luar(r.body)[:5]))
    # F1-T73: kode QR (gambar data: dari Keycloak sendiri) dan kunci teks pada mode manual.
    periksa(re.search(r'<img id="kc-totp-secret-qr-code" src="data:image/png;base64,[^"]{200,}"', r.body) is not None
            and "kc-totp-secret-key" not in r.body and "mode-manual" in r.body and "Tidak bisa memindai?" in r.body,
            f"[{realm}] pendaftaran TOTP menampilkan kode QR dan tautan 'Tidak bisa memindai?' berbahasa Indonesia")
    tautan = next((h for i, h in k.Page(r.body).links if i == "mode-manual"), None)
    if tautan:
        rm = ikuti(b, b.open(urllib.parse.urljoin(BASE, tautan)))
        kunci = k.Page(rm.body).text("kc-totp-secret-key") or ""
        periksa(re.fullmatch(r"[A-Z2-7]{4}( [A-Z2-7]{4}){3,}", kunci) is not None and "Algoritma" in rm.body and "Pindai kode QR" in rm.body
                and k.Page(rm.body).form("kc-totp-settings-form") is not None,
                f"[{realm}] mode manual menampilkan kunci teks (basis 32, berkelompok) dan tautan kembali ke kode QR", kunci)
        periksa(user.otp_key is None and k.Page(rm.body).form("kc-totp-settings-form")["inputs"].get("totpSecret", "").replace(" ", "")
                == k.Page(r.body).form("kc-totp-settings-form")["inputs"].get("totpSecret", "").replace(" ", ""),
                f"[{realm}] kunci teks dan kode QR memakai rahasia yang sama (formulir tersembunyi identik)")
    r = daftar_mfa(b, r, user)
    periksa(k.Page(r.body).form("kc-recovery-codes-settings-form") is not None and "Kode pemulihan hanya ditampilkan sekali" in r.body,
            f"[{realm}] halaman kode pemulihan bertema dan berbahasa Indonesia")
    periksa(not url_luar(r.body), f"[{realm}] halaman kode pemulihan tanpa URL ke domain luar", "; ".join(url_luar(r.body)[:5]))
    kode_tampil = re.findall(r"<li>([A-Z0-9]{4}-[A-Z0-9]{4}-[A-Z0-9]{4})</li>", r.body)
    kode_form = k.Page(r.body).form("kc-recovery-codes-settings-form")["inputs"].get("generatedRecoveryAuthnCodes", "").split(",")
    periksa(len(kode_tampil) == 12 and [c.replace("-", "") for c in kode_tampil] == kode_form and len(set(kode_tampil)) == 12,
            f"[{realm}] halaman kode pemulihan menampilkan 12 kode berbeda yang sama dengan yang disimpan", str(len(kode_tampil)))
    periksa("Warning alert" not in r.body and "en-US" not in r.body and "Peringatan" in r.body and "kcRecoveryCodesConfirmationCheck" in r.body,
            f"[{realm}] halaman kode pemulihan: teks pembaca layar dan tanggal unduhan berbahasa Indonesia, ada kotak konfirmasi simpan")
    simpan_kode_pemulihan(b, r, user)
    b, _, r = mulai(realm)
    r = kirim_password(b, r, user.email, user.password)
    periksa("kc-cs-hint" in r.body and "Layanan Pelanggan" in r.body and "Kehilangan perangkat autentikator dan kode pemulihan" in r.body,
            f"[{realm}] layar kode OTP memuat petunjuk menghubungi Layanan Pelanggan (US-103 AC8)")
    periksa(k.Page(r.body).form("kc-otp-login-form") is not None and "Kode 6 digit" in r.body and "Pakai cara lain" in r.body and 'lang="id"' in r.body,
            f"[{realm}] halaman OTP berbahasa Indonesia dengan tautan kode pemulihan")
    teks_kode = k.unescape(r.body)
    for t in TEKS_DESAIN_ADMIN_KODE:
        periksa(t in teks_kode, f"[{realm}] teks rancangan ada di halaman kode autentikator: {t[:50]}")
    periksa(user.email in teks_kode and 'id="reset-login"' in r.body and "rs-bo-langkah__butir--selesai" in r.body
            and r.body.count('aria-current="step"') == 1 and r.body.count("data-watermark") == 1,
            f"[{realm}] halaman kode: akun yang masuk dengan tautan Ganti, langkah 1 selesai, langkah 2 aktif, satu watermark")
    periksa(not re.search(r"\bon[a-z]+=", r.body.split("</head>", 1)[-1]) and "javascript:" not in r.body,
            f"[{realm}] badan halaman kode tanpa penangan event sebaris dan tanpa tautan javascript:")
    cek_kode_kotak_admin(realm, r.body, galat=False, nama="halaman kode autentikator")
    br, rr = buka_kode_pemulihan(realm, user)
    periksa(rr is not None and "kc-cs-hint" in rr.body and "Layanan Pelanggan" in rr.body and "Kode pemulihan #" in rr.body,
            f"[{realm}] layar kode pemulihan memuat petunjuk Layanan Pelanggan dan label berbahasa Indonesia")
    periksa(not url_luar(r.body), f"[{realm}] halaman OTP tanpa URL ke domain luar", "; ".join(url_luar(r.body)[:5]))
    r = kirim_otp(b, r, user.kode_salah())
    periksa(k.Page(r.body).form("kc-otp-login-form") is not None and "Kode tidak sesuai." in r.body,
            f"[{realm}] kode OTP salah: pesan berbahasa Indonesia")
    cek_kode_kotak_admin(realm, r.body, galat=True, nama="halaman kode autentikator, kode salah")


def baca_email(setelah):
    """Pesan baru di penangkap SMTP sejak daftar `setelah`."""
    for _ in range(20):
        ls = subprocess.run(["docker", "exec", SINK, "sh", "-c", "ls /tmp/mail 2>/dev/null"], capture_output=True, text=True).stdout.split()
        baru = [f for f in ls if f not in setelah]
        if baru:
            raw = subprocess.run(["docker", "exec", SINK, "cat", "/tmp/mail/" + baru[0]], capture_output=True, text=True).stdout
            return baru[0], raw
        time.sleep(0.5)
    return None, None


def daftar_email():
    return subprocess.run(["docker", "exec", SINK, "sh", "-c", "ls /tmp/mail 2>/dev/null"], capture_output=True, text=True).stdout.split()


def tautan_atur_ulang(raw):
    m = email.message_from_string(raw)
    for part in m.walk():
        if part.get_content_type() == "text/plain":
            txt = part.get_payload(decode=True).decode("utf-8", "replace")
            found = re.search(r"(https?://\S+/login-actions/action-token\?\S+)", txt)
            if found:
                return found.group(1)
    return None


def klaim(token_akses):
    import base64
    bagian = token_akses.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(bagian + "=" * (-len(bagian) % 4)))


def sesi_aktif(realm, user):
    """Sesi login lengkap (password + faktor kedua) beserta token; None bila gagal."""
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, user.email, user.password)
    r = kirim_f2(realm, b, r, kode_f2_benar(realm, user))
    code = kode_dari(r, realm)
    if code is None:
        return None
    t = tukar_kode(realm, code, verifier)
    return t.json() if t.status == 200 else None


def teks_email(raw):
    """(subjek terurai, gabungan bagian teks dan HTML terurai) dari pesan MIME."""
    m = email.message_from_string(raw)
    subjek = str(email.header.make_header(email.header.decode_header(m.get("Subject", ""))))
    isi = []
    for part in m.walk():
        if part.get_content_maintype() == "text":
            isi.append(part.get_payload(decode=True).decode(part.get_content_charset() or "utf-8", "replace"))
    return subjek, "\n".join(isi)


SUBJEK_PASSWORD_DIUBAH = "Password akun Ruang Sehat Anda telah diubah"


def cek_atur_ulang_tidak_melewati_otp(realm, user):
    print(f"== [{realm}] atur ulang password tidak melewati OTP (US-103 AC4e) dan mengakhiri semua sesi (AC4d, TD-27)")
    # Konfigurasi relay produksi tetap diperiksa di cek_konfigurasi.
    asli = smtp_ke_penangkap(realm)
    try:
        # TD-27: sesi yang sudah berjalan sebelum atur ulang (perangkat lain / penyerang dengan sesi curian).
        lama = sesi_aktif(realm, user)
        periksa(lama is not None, f"[{realm}] sesi aktif sebelum atur ulang tersedia (password + OTP)")
        sid_lama = klaim(lama["access_token"]).get("sid") if lama else None
        password_lama = user.password
        sebelum = daftar_email()
        b, _, r = mulai(realm)
        tautan = [h for _, h in k.Page(r.body).links if "reset-credentials" in (h or "")]
        periksa(bool(tautan), f"[{realm}] tautan lupa password ada di halaman login")
        if not tautan:
            return
        r = ikuti(b, b.open(tautan[0]))
        f = k.Page(r.body).form("kc-reset-password-form")
        r = ikuti(b, b.open(f["action"], dict(f["inputs"], username=user.email)))
        nama, raw = baca_email(sebelum)
        link = tautan_atur_ulang(raw) if raw else None
        periksa(link is not None, f"[{realm}] email atur ulang terkirim lewat SMTP realm dan memuat tautan token aksi")
        if not link:
            return
        b2 = k.Browser(BASE)
        r = ikuti(b2, b2.open(link))
        p = k.Page(r.body)
        periksa(formulir_f2(realm, r) and p.form("kc-passwd-update-form") is None,
                f"[{realm}] tautan atur ulang membuka formulir kode faktor kedua, bukan formulir password baru")
        sebelum_gagal = percobaan_gagal(realm, user.id).get("numSecondaryAuthFailures", 0)
        r = kirim_f2(realm, b2, r, kode_f2_salah(realm, user))
        p = k.Page(r.body)
        periksa(p.form("kc-passwd-update-form") is None and kode_dari(r, realm) is None,
                f"[{realm}] OTP salah di alur atur ulang tidak membuka formulir password baru")
        sesudah = percobaan_gagal(realm, user.id)
        periksa(sesudah.get("numSecondaryAuthFailures", 0) == sebelum_gagal + 1 and sesudah.get("numFailures", 0) >= 1,
                f"[{realm}] OTP salah di alur atur ulang dihitung penguncian (F1-T74)", str(sesudah))
        r = kirim_f2(realm, b2, r, kode_f2_benar(realm, user))
        p = k.Page(r.body)
        f = p.form("kc-passwd-update-form")
        periksa(f is not None, f"[{realm}] kode faktor kedua benar baru membuka formulir password baru")
        if f:
            # TD-27: formulir atur ulang selalu mengirim logout-sessions=on, tanpa kotak pilihan (bawaan keycloak.v2
            # tidak tercentang); UpdatePassword 26.8.2 lalu mengakhiri semua sesi lain, online dan offline (SRC-770).
            periksa(f["inputs"].get("logout-sessions") == "on" and 'type="checkbox"' not in r.body
                    and 'id="rs-logout-info"' in r.body,
                    f"[{realm}] formulir password baru mengirim logout-sessions=on tanpa pilihan dan memberi tahu semua sesi diakhiri",
                    str(f["inputs"].get("logout-sessions")))
            baru = "Baru-" + secrets.token_urlsafe(12)
            mulai_ms = int(time.time() * 1000) - 5000
            email_sebelum_simpan = daftar_email()
            time.sleep(JEDA)
            r = ikuti(b2, b2.open(f["action"], dict(f["inputs"], **{"password-new": baru, "password-confirm": baru})))
            user.password = baru
            if lama:
                rs_ = segarkan(realm, lama["refresh_token"])
                periksa(rs_.status == 400 and (rs_.json() or {}).get("error") == "invalid_grant",
                        f"[{realm}] token penyegar sesi lama ditolak seketika setelah atur ulang: sesi Keycloak berakhir (US-103 AC4d)",
                        f"HTTP {rs_.status}")
            ev = ADMIN.get(f"{realm}/events?user={user.id}&dateFrom={mulai_ms}&max=50")
            jenis = sorted({e.get("type") for e in ev})
            print(f"  INFO [{realm}] event Keycloak saat atur ulang: {jenis}")
            keluar = [e for e in ev if e.get("type") == "LOGOUT" and e.get("sessionId") == sid_lama
                      and (e.get("details") or {}).get("logout_triggered_by_required_action") == "UPDATE_PASSWORD"]
            periksa(sid_lama is not None and len(keluar) == 1 and keluar[0].get("ipAddress"),
                    f"[{realm}] event LOGOUT untuk sesi lama (sessionId = klaim sid, beralamat IP) tercatat: dasar pencabutan "
                    f"session_revocation oleh rs-backend worker (TD-27)", str(jenis))
            ganti = [e for e in ev if e.get("type") == "UPDATE_CREDENTIAL" and (e.get("details") or {}).get("credential_type") == "password"
                     and not e.get("error")]
            periksa(len(ganti) == 1, f"[{realm}] event UPDATE_CREDENTIAL password tercatat sekali (E-04 lewat pengambil event)", str(jenis))
            nama, raw = baca_email(email_sebelum_simpan)
            subjek, isi = teks_email(raw) if raw else ("", "")
            # Frasa khas tema: korporat "Member Area HR", pasien/admin "aplikasi Ruang Sehat"; jatuh ke tema lain membuat gagal (TD-81).
            khas = ("Member Area HR" in isi) if realm == "korporat" else ("halaman masuk aplikasi Ruang Sehat" in isi and "Member Area HR" not in isi)
            periksa(subjek == SUBJEK_PASSWORD_DIUBAH and "Layanan Pelanggan" in isi and khas,
                    f"[{realm}] email pemberitahuan 'password diubah' terkirim ke email akun lewat SMTP realm (US-103 AC4d, KEPUTUSAN-200)",
                    subjek)
            if raw:
                periksa(not re.search(r"\b\d{1,3}(?:\.\d{1,3}){3}\b", isi) and "http" not in isi.lower()
                        and baru not in raw and password_lama not in raw and "action-token" not in raw,
                        f"[{realm}] email pemberitahuan tanpa alamat IP, tautan, atau password")
            periksa(kode_dari(r, realm) is None,
                    f"[{realm}] setelah password baru tersimpan, atur ulang TIDAK menerbitkan kode otorisasi (US-103 AC4d, TD-16)",
                    (r.location or "")[:80])
            _, _, rs = mulai(realm, browser=b2)
            periksa(kode_dari(rs, realm) is None and k.Page(rs.body).form("kc-form-login") is not None,
                    f"[{realm}] sesi peramban atur ulang tidak menjadi sesi login: permintaan otorisasi baru meminta login dari awal")
            b3, _, r3 = mulai(realm)
            r3 = kirim_password(b3, r3, user.email, baru)
            periksa(formulir_f2(realm, r3) and kode_dari(r3, realm) is None,
                    f"[{realm}] setelah atur ulang, login dengan password baru tetap meminta faktor kedua")
            b4, _, r4 = mulai(realm)
            sebelum_gagal = daftar_email()
            r4 = kirim_password(b4, r4, user.email, password_lama)
            periksa(not formulir_f2(realm, r4) and kode_dari(r4, realm) is None
                    and pesan_galat(r4) == PESAN_SERAGAM,
                    f"[{realm}] password lama tidak dapat dipakai setelah atur ulang (pesan seragam)")
            periksa(tunggu_tanpa_email_baru(sebelum_gagal),
                    f"[{realm}] login gagal tidak mengirim email (listener email hanya UPDATE_PASSWORD, PRD §2.2)")
        r = ikuti(k.Browser(BASE), k.Browser(BASE).open(link))
        periksa(k.Page(r.body).form("kc-passwd-update-form") is None and not formulir_f2(realm, r),
                f"[{realm}] tautan atur ulang yang sudah dipakai ditolak")
    finally:
        pulihkan_smtp(realm, asli)


# ------------------------------------------------------------- ubah password saat login (F1-T76, US-103 AC6)

# Per realm: admin memakai teks tema ruang-sehat (TOTP), pasien teks tema ruang-sehat-pasien (kode WhatsApp, B48-T3).
PESAN_AUTENTIKASI_ULANG = {
    "admin": "Demi keamanan akun, masukkan lagi password Anda saat ini, lalu kode dari aplikasi autentikator.",
    "pasien": "Demi keamanan akun, masukkan lagi password Anda saat ini, lalu kode dari WhatsApp.",
    "nakes": "Demi keamanan akun, masukkan lagi password Anda saat ini, lalu kode dari WhatsApp.",
}


def isian(f, **ubah):
    """Isian formulir untuk dikirim: kotak centang tak tercentang (None) dan isian yang di-set None tidak ikut, seperti peramban."""
    d = {n: v for n, v in f["inputs"].items() if v is not None}
    d.update(ubah)
    return {n: v for n, v in d.items() if v is not None}


def sesi_peramban(realm, user):
    """Sesi login lengkap (password + OTP) di peramban sendiri: (peramban, token) atau (peramban, None)."""
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, user.email, user.password)
    r = kirim_f2(realm, b, r, kode_f2_benar(realm, user))
    code = kode_dari(r, realm)
    if code is None:
        return b, None
    t = tukar_kode(realm, code, verifier)
    return b, (t.json() if t.status == 200 else None)


def mulai_aksi(realm, b, aksi, prompt=None):
    """Permintaan otorisasi ber-kc_action (AIA) di peramban yang sudah memegang sesi SSO."""
    ekstra = {"kc_action": aksi}
    if prompt:
        ekstra["prompt"] = prompt
    b, verifier, r = mulai(realm, browser=b, ekstra=ekstra)
    return verifier, ikuti(b, r)


def kirim_password_ulang(b, r, password, username=None):
    """Formulir autentikasi ulang: nama pengguna sudah ditetapkan Keycloak, yang dikirim hanya password."""
    f = k.Page(r.body).form("kc-form-login")
    if not f:
        raise RuntimeError("formulir autentikasi ulang tidak ditemukan")
    data = {"password": password, "credentialId": ""}
    if username is not None:
        data["username"] = username
    time.sleep(JEDA)
    return ikuti(b, b.open(f["action"], data))


def status_aksi(r):
    q = urllib.parse.parse_qs(urllib.parse.urlsplit(r.location or "").query)
    return q.get("kc_action_status", [None])[0]


def autentikasi_ulang(realm, b, user, prompt=None):
    """kc_action=UPDATE_PASSWORD lalu password + OTP benar. Mengembalikan (verifier, respons berikutnya)."""
    verifier, r = mulai_aksi(realm, b, "UPDATE_PASSWORD", prompt=prompt)
    r = kirim_password_ulang(b, r, user.password)
    r = kirim_f2(realm, b, r, kode_f2_benar(realm, user))
    return verifier, r


def cek_ubah_password_saat_login(realm):
    print(f"== [{realm}] ubah password saat login: kc_action=UPDATE_PASSWORD, autentikasi ulang password + OTP (US-103 AC6, KEPUTUSAN-585)")
    user = user_mfa(realm, "ubahpw")
    if user is None:
        return
    lain = sesi_aktif(realm, user)
    periksa(lain is not None, f"[{realm}] sesi di perangkat lain tersedia sebelum ubah password")
    b, kini = sesi_peramban(realm, user)
    periksa(kini is not None, f"[{realm}] sesi yang sedang dipakai tersedia (password + OTP)")
    if lain is None or kini is None:
        return
    sid_lain = klaim(lain["access_token"]).get("sid")
    sid_kini = klaim(kini["access_token"]).get("sid")
    time.sleep(2)  # maxAuthAge(0): autentikasi terakhir sudah lewat, cookie SSO saja tidak cukup
    asli = smtp_ke_penangkap(realm)
    try:
        # Tanpa prompt=login: penegakan oleh Keycloak sendiri, bukan oleh parameter yang dikirim klien.
        verifier, r = mulai_aksi(realm, b, "UPDATE_PASSWORD")
        p = k.Page(r.body)
        f = p.form("kc-form-login")
        periksa(f is not None and "username" not in f["inputs"] and "password" in f["inputs"]
                and p.form("kc-passwd-update-form") is None and kode_dari(r, realm) is None,
                f"[{realm}] kc_action=UPDATE_PASSWORD pada sesi SSO aktif (tanpa prompt=login) meminta password saat ini dulu, "
                f"nama pengguna tidak dapat diganti (maxAuthAge 0, KEPUTUSAN-585)", f"HTTP {r.status} {p.form_ids()}")
        periksa(p.text("kc-login-notice") == PESAN_AUTENTIKASI_ULANG[realm], f"[{realm}] halaman autentikasi ulang menjelaskan alasannya",
                repr(p.text("kc-login-notice")))
        if f is None:
            return
        # Negatif: password saat ini salah.
        r = kirim_password_ulang(b, r, "Salah-" + secrets.token_urlsafe(10))
        p = k.Page(r.body)
        periksa(p.form("kc-passwd-update-form") is None and p.form(FORM_F2[realm]) is None and kode_dari(r, realm) is None
                and pesan_galat(r) == PESAN_SERAGAM,
                f"[{realm}] autentikasi ulang dengan password saat ini salah ditolak (pesan seragam), tanpa formulir password baru")
        # Negatif: menyisipkan akun lain di formulir autentikasi ulang tidak mengganti pengguna.
        orang_lain = UserUji(realm, "sisip")
        r = kirim_password_ulang(b, r, orang_lain.password, username=orang_lain.email)
        p = k.Page(r.body)
        periksa(p.form("kc-passwd-update-form") is None and p.form("kc-totp-settings-form") is None
                and p.form(FORM_F2[realm]) is None and kode_dari(r, realm) is None,
                f"[{realm}] autentikasi ulang dengan email dan password akun lain tidak beralih ke akun itu", str(p.form_ids()))
        r = kirim_password_ulang(b, r, user.password)
        p = k.Page(r.body)
        periksa(p.form(FORM_F2[realm]) is not None and p.form("kc-passwd-update-form") is None,
                f"[{realm}] password saat ini benar belum cukup: autentikasi ulang berlanjut ke OTP")
        # Negatif: OTP salah.
        r = kirim_f2(realm, b, r, kode_f2_salah(realm, user))
        p = k.Page(r.body)
        periksa(p.form("kc-passwd-update-form") is None and p.form(FORM_F2[realm]) is not None and kode_dari(r, realm) is None,
                f"[{realm}] OTP salah saat autentikasi ulang tidak membuka formulir password baru")
        r = kirim_f2(realm, b, r, kode_f2_benar(realm, user))
        p = k.Page(r.body)
        f = p.form("kc-passwd-update-form")
        periksa(f is not None, f"[{realm}] password saat ini + OTP benar membuka formulir password baru")
        if f is None:
            return
        periksa(set(isian(f)) >= {"password-new", "password-confirm"} and "password" not in f["inputs"],
                f"[{realm}] formulir hanya meminta password baru dan ulangannya; password lama digantikan autentikasi ulang (KEPUTUSAN-585)",
                str(sorted(f["inputs"])))
        kotak = re.search(r'<input[^>]*name="logout-sessions"[^>]*>', r.body)
        periksa(f["inputs"].get("logout-sessions") == "on" and kotak is not None and 'type="checkbox"' in kotak.group(0)
                and 'id="rs-logout-info"' not in r.body and "cancel-aia" in r.body,
                f"[{realm}] kotak 'Keluar dari perangkat lain' tampil dan tercentang bawaan, ada tombol batal (KEPUTUSAN-198 butir 2)",
                str(f["inputs"].get("logout-sessions")))
        mulai_ms = int(time.time() * 1000) - 5000
        # Negatif: password baru melanggar kebijakan (NFR-SEC-03, US-101 AC1a).
        for nilai, alasan in (("Ab-1234", "7 karakter"), (user.email, "sama dengan email"), ("A" * 129, "129 karakter"), ("", "kosong")):
            time.sleep(JEDA)
            r = ikuti(b, b.open(f["action"], isian(f, **{"password-new": nilai, "password-confirm": nilai})))
            f2 = k.Page(r.body).form("kc-passwd-update-form")
            periksa(f2 is not None and kode_dari(r, realm) is None and status_aksi(r) is None,
                    f"[{realm}] password baru {alasan} ditolak, formulir tampil lagi")
            f = f2 or f
        time.sleep(JEDA)
        r = ikuti(b, b.open(f["action"], isian(f, **{"password-new": "Beda-" + secrets.token_urlsafe(10),
                                                     "password-confirm": "Lain-" + secrets.token_urlsafe(10)})))
        f2 = k.Page(r.body).form("kc-passwd-update-form")
        periksa(f2 is not None and kode_dari(r, realm) is None, f"[{realm}] ulangan password baru yang berbeda ditolak")
        f = f2 or f
        password_lama = user.password
        baru = "Baru-" + secrets.token_urlsafe(12)
        email_sebelum = daftar_email()
        time.sleep(JEDA)
        r = ikuti(b, b.open(f["action"], isian(f, **{"password-new": baru, "password-confirm": baru})))
        code = kode_dari(r, realm)
        periksa(code is not None and status_aksi(r) == "success",
                f"[{realm}] password baru tersimpan, kembali ke aplikasi dengan kc_action_status=success", (r.location or "")[:120])
        if code is None:
            return
        user.password = baru
        t = tukar_kode(realm, code, verifier)
        periksa(t.status == 200, f"[{realm}] kode otorisasi setelah ubah password dapat ditukar", f"HTTP {t.status}")
        rs = segarkan(realm, lain["refresh_token"])
        periksa(rs.status == 400 and (rs.json() or {}).get("error") == "invalid_grant",
                f"[{realm}] opsi tercentang: token penyegar perangkat lain ditolak seketika (sesi Keycloak lain berakhir)", f"HTTP {rs.status}")
        rk = segarkan(realm, kini["refresh_token"])
        periksa(rk.status == 200, f"[{realm}] sesi yang sedang dipakai tetap berjalan setelah ubah password (KEPUTUSAN-198 butir 2)",
                f"HTTP {rk.status}")
        ev = ADMIN.get(f"{realm}/events?user={user.id}&dateFrom={mulai_ms}&max=100")
        jenis = sorted({e.get("type") for e in ev})
        print(f"  INFO [{realm}] event Keycloak saat ubah password: {jenis}")
        ganti = [e for e in ev if e.get("type") == "UPDATE_CREDENTIAL" and (e.get("details") or {}).get("credential_type") == "password"
                 and not e.get("error")]
        tolak = [e for e in ev if e.get("type") == "UPDATE_CREDENTIAL_ERROR"]
        # Tepat lima penolakan di atas: 7/129 karakter dan sama dengan email (password_rejected), kosong (password_missing),
        # ulangan berbeda (password_confirm_error); kode galat dari UpdatePassword 26.8.2 (SRC-1008).
        galat_tolak = sorted(e.get("error") or "" for e in tolak)
        periksa(len(ganti) == 1 and galat_tolak == ["password_confirm_error", "password_missing", "password_rejected",
                                                     "password_rejected", "password_rejected"],
                f"[{realm}] UPDATE_CREDENTIAL password tercatat sekali dan tepat lima penolakan sebagai UPDATE_CREDENTIAL_ERROR "
                f"dengan kode galatnya (E-04 lewat pengambil event)", f"{len(ganti)}/{galat_tolak}")
        periksa(not any(baru in json.dumps(e) or password_lama in json.dumps(e) for e in ev),
                f"[{realm}] event Keycloak tidak memuat nilai password lama atau baru")
        keluar = [e for e in ev if e.get("type") == "LOGOUT"
                  and (e.get("details") or {}).get("logout_triggered_by_required_action") == "UPDATE_PASSWORD"]
        sid_keluar = {e.get("sessionId") for e in keluar}
        periksa(sid_lain in sid_keluar and sid_kini not in sid_keluar,
                f"[{realm}] event LOGOUT hanya untuk sesi perangkat lain (dasar session_revocation oleh rs-backend worker)",
                str(len(keluar)))
        nama, raw = baca_email(email_sebelum)
        subjek, isi = teks_email(raw) if raw else ("", "")
        periksa(subjek == SUBJEK_PASSWORD_DIUBAH and baru not in (raw or "") and password_lama not in (raw or ""),
                f"[{realm}] email pemberitahuan 'password diubah' terkirim tanpa password", subjek)
        b3, _, r3 = mulai(realm)
        r3 = kirim_password(b3, r3, user.email, password_lama)
        periksa(k.Page(r3.body).form(FORM_F2[realm]) is None and pesan_galat(r3) == PESAN_SERAGAM,
                f"[{realm}] password lama tidak dapat dipakai setelah diubah (pesan seragam)")
        b4, _, r4 = mulai(realm)
        r4 = kirim_password(b4, r4, user.email, baru)
        periksa(k.Page(r4.body).form(FORM_F2[realm]) is not None and kode_dari(r4, realm) is None,
                f"[{realm}] password baru dipakai masuk dan tetap meminta OTP")
    finally:
        pulihkan_smtp(realm, asli)


def cek_ubah_password_pilihan(realm):
    print(f"== [{realm}] ubah password saat login: prompt=none, batal, kotak tidak dicentang, aksi yang dimatikan")
    user = user_mfa(realm, "ubahpw2")
    if user is None:
        return
    lain = sesi_aktif(realm, user)
    b, kini = sesi_peramban(realm, user)
    if lain is None or kini is None:
        periksa(False, f"[{realm}] dua sesi tersedia untuk uji pilihan ubah password")
        return
    time.sleep(2)
    # prompt=none tidak boleh mengubah password diam-diam: autentikasi ulang butuh interaksi.
    _, r = mulai_aksi(realm, b, "UPDATE_PASSWORD", prompt="none")
    galat_none = urllib.parse.parse_qs(urllib.parse.urlsplit(r.location or "").query).get("error", [None])[0]
    periksa(k.Page(r.body).form("kc-passwd-update-form") is None and kode_dari(r, realm) is None
            and (r.location or "").startswith(KLIEN[realm]["redirect"]) and galat_none in ("login_required", "interaction_required"),
            f"[{realm}] kc_action=UPDATE_PASSWORD dengan prompt=none kembali ke klien dengan error login_required/interaction_required, "
            f"tanpa formulir password baru atau kode", (r.location or "")[:160])
    asli = smtp_ke_penangkap(realm)
    try:
        # Batal: password tidak berubah.
        _, r = autentikasi_ulang(realm, b, user, prompt="login")
        f = k.Page(r.body).form("kc-passwd-update-form")
        periksa(f is not None, f"[{realm}] prompt=login + kc_action: password + OTP membuka formulir password baru")
        if f is None:
            return
        time.sleep(JEDA)
        r = ikuti(b, b.open(f["action"], isian(f, **{"password-new": None, "password-confirm": None, "logout-sessions": None,
                                                     "cancel-aia": "true"})))
        periksa(status_aksi(r) == "cancelled", f"[{realm}] tombol batal kembali ke aplikasi dengan kc_action_status=cancelled",
                (r.location or "")[:120])
        b2, _, r2 = mulai(realm)
        r2 = kirim_password(b2, r2, user.email, user.password)
        periksa(k.Page(r2.body).form(FORM_F2[realm]) is not None, f"[{realm}] setelah batal, password lama tetap berlaku")
        # Kotak tidak dicentang: sesi lain tetap hidup (pilihan pengguna).
        if realm in REALM_WA:
            # Batas relay 5 kirim kode per akun per 15 menit (KEPUTUSAN-463): pengguna dan dua sesi baru untuk bagian ini.
            user = user_mfa(realm, "ubahpw3")
            lain = sesi_aktif(realm, user) if user is not None else None
            b, kini = sesi_peramban(realm, user) if user is not None else (None, None)
            if lain is None or kini is None:
                periksa(False, f"[{realm}] dua sesi baru tersedia untuk uji kotak tidak dicentang")
                return
        time.sleep(2)
        _, r = autentikasi_ulang(realm, b, user, prompt="login")
        f = k.Page(r.body).form("kc-passwd-update-form")
        if f is None:
            periksa(False, f"[{realm}] formulir password baru tersedia untuk uji kotak tidak dicentang")
            return
        baru = "Baru-" + secrets.token_urlsafe(12)
        time.sleep(JEDA)
        r = ikuti(b, b.open(f["action"], isian(f, **{"password-new": baru, "password-confirm": baru, "logout-sessions": None})))
        periksa(kode_dari(r, realm) is not None and status_aksi(r) == "success", f"[{realm}] password baru tersimpan tanpa mencentang kotak")
        user.password = baru
        rs = segarkan(realm, lain["refresh_token"])
        periksa(rs.status == 200, f"[{realm}] kotak tidak dicentang: sesi perangkat lain tetap berjalan", f"HTTP {rs.status}")
    finally:
        pulihkan_smtp(realm, asli)
    # Aksi yang dimatikan di realm tidak dijalankan walau diminta lewat kc_action.
    for aksi in ("UPDATE_EMAIL", "delete_account"):
        if realm in REALM_WA:
            # Batas relay 5 kirim kode per akun per 15 menit: pengguna dan sesi baru per aksi.
            user = user_mfa(realm, f"aksimati-{aksi.lower().replace('_', '')}")
            b, kini = sesi_peramban(realm, user) if user is not None else (None, None)
            if kini is None:
                periksa(False, f"[{realm}] sesi baru tersedia untuk uji kc_action={aksi}")
                continue
        time.sleep(1)
        _, r = mulai_aksi(realm, b, aksi, prompt="login")
        if k.Page(r.body).form("kc-form-login") is not None:
            r = kirim_password_ulang(b, r, user.password)
            if k.Page(r.body).form(FORM_F2[realm]) is not None:
                r = kirim_f2(realm, b, r, kode_f2_benar(realm, user))
        p = k.Page(r.body)
        periksa(kode_dari(r, realm) is not None and status_aksi(r) == "error"
                and not any(x in p.form_ids() for x in ("kc-update-email-form", "kc-delete-account-form")),
                f"[{realm}] kc_action={aksi} (dimatikan di realm) tidak dijalankan: kc_action_status=error", (r.location or "")[:120])


def cek_grant_password(realm, user):
    r = k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/token",
                  form={"grant_type": "password", "client_id": "admin-cli", "username": user.email, "password": user.password})
    periksa(r.status in (400, 401) and "access_token" not in (r.json() or {}), f"[{realm}] grant password lewat admin-cli ditolak", f"HTTP {r.status}")


def smtp_ke_penangkap(realm):
    """Mode sink: SMTP realm sementara ke penangkap uji (tanpa TLS, 127.0.0.1 namespace Keycloak); mengembalikan
    konfigurasi asli untuk dipulihkan dengan pulihkan_smtp(). Mode relay: konfigurasi realm tidak diubah (email
    lewat relay ADR-026 sungguhan); mengembalikan None."""
    if EMAIL_MODE == "relay":
        return None
    asli = ADMIN.get(realm).get("smtpServer") or {}
    ADMIN.call("PUT", realm, {"smtpServer": dict(asli, host="127.0.0.1", port=SINK_PORT, starttls="false")})
    return asli


def pulihkan_smtp(realm, asli):
    if asli is None:
        return
    ADMIN.call("PUT", realm, {"smtpServer": asli})
    periksa((ADMIN.get(realm).get("smtpServer") or {}) == asli, f"[{realm}] SMTP realm dikembalikan ke konfigurasi relay setelah fixture")


def cek_verifikasi_email_dulu(realm):
    if realm in REALM_WA:
        cek_verifikasi_email_dulu_wa(realm)
        return
    print(f"== [{realm}] verifikasi email sebelum pendaftaran TOTP (pre-account hijack)")
    user = UserUji(realm, "belumverif", email_terverifikasi=False)
    asli = smtp_ke_penangkap(realm)
    try:
        b, _, r = mulai(realm)
        p = k.Page(r.body)
        time.sleep(JEDA)
        r = b.open(p.form("kc-form-login")["action"], {"username": user.email, "password": user.password, "credentialId": ""})
        pertama = r.location or ""
        periksa("execution=VERIFY_EMAIL" in pertama, f"[{realm}] email belum terverifikasi: required action pertama Verify Email",
                pertama.split("?")[0] if pertama else f"HTTP {r.status}")
        r = ikuti(b, r)
        p = k.Page(r.body)
        periksa("template: login-verify-email.ftl" in r.body and p.form("kc-totp-settings-form") is None and kode_dari(r, realm) is None,
                f"[{realm}] halaman pertama setelah password adalah verifikasi email, tanpa formulir TOTP dan tanpa kode otorisasi")
        if "execution=VERIFY_EMAIL" in pertama:
            r = ikuti(b, b.open(pertama.replace("execution=VERIFY_EMAIL", "execution=CONFIGURE_TOTP")))
            periksa(k.Page(r.body).form("kc-totp-settings-form") is None and kode_dari(r, realm) is None,
                    f"[{realm}] membuka langsung Configure OTP sebelum email terverifikasi tidak menampilkan formulir TOTP")
        creds = [c["type"] for c in ADMIN.get(f"{realm}/users/{user.id}/credentials")]
        periksa("otp" not in creds, f"[{realm}] user dengan email belum terverifikasi tidak memiliki kredensial OTP", str(creds))
    finally:
        pulihkan_smtp(realm, asli)


# ------------------------------------------------------------------------------- relay email (F1-T36)


def docker_out(*args):
    return subprocess.run(["docker", *args], capture_output=True, text=True)


def ses_mode(status):
    """Jawaban tiruan SES berikutnya: 200 (sukses) atau kode galat HTTP."""
    r = docker_out("exec", SINK, "sh", "-c", f"echo {int(status)} > /tmp/ses-mode")
    if r.returncode != 0:
        raise RuntimeError("mode tiruan SES tidak dapat diubah")


def ses_json(nama_eml):
    """Isi JSON permintaan SendEmail yang menghasilkan <n>.eml."""
    n = nama_eml.split(".")[0]
    r = docker_out("exec", SINK, "cat", f"/tmp/ses-json/{n}.json")
    return json.loads(r.stdout) if r.returncode == 0 and r.stdout else None


def ses_tanda_tangan_buruk():
    r = docker_out("exec", SINK, "sh", "-c", "cat /tmp/ses-json/bad-signature 2>/dev/null | wc -l")
    return int((r.stdout or "0").strip() or 0)


def tunggu_tanpa_email_baru(sebelum, detik=3):
    batas = time.time() + detik
    while time.time() < batas:
        if [f for f in daftar_email() if f not in sebelum]:
            return False
        time.sleep(0.5)
    return True


def kirim_verifikasi(realm, user):
    return ADMIN.call("PUT", f"{realm}/users/{user.id}/send-verify-email")


def smtp_sementara(realm, **ubah):
    asli = ADMIN.get(realm).get("smtpServer") or {}
    ADMIN.call("PUT", realm, {"smtpServer": dict(asli, **ubah)})
    return asli


def pulihkan_smtp_relay(realm, asli):
    ADMIN.call("PUT", realm, {"smtpServer": asli})
    periksa((ADMIN.get(realm).get("smtpServer") or {}) == asli, f"[{realm}] SMTP realm dikembalikan ke relay setelah uji negatif")


def kirim_lupa_password(realm, email_):
    """Alur "lupa password" di halaman login; mengembalikan respons sesudah formulir dikirim."""
    b, _, r = mulai(realm)
    tautan = [h for _, h in k.Page(r.body).links if "reset-credentials" in (h or "")]
    if not tautan:
        raise RuntimeError("tautan lupa password tidak ditemukan")
    r = ikuti(b, b.open(tautan[0]))
    f = k.Page(r.body).form("kc-reset-password-form")
    return ikuti(b, b.open(f["action"], dict(f["inputs"], username=email_)))


def teks_halaman(r):
    """Teks halaman tanpa tag dan tanpa nilai yang berubah per permintaan (untuk membandingkan dua halaman)."""
    body = re.sub(r"<script.*?</script>", "", r.body or "", flags=re.S)
    body = re.sub(r"<[^>]+>", " ", body)
    body = re.sub(r"(session_code|execution|tab_id|client_data)=[^&\s\"']+", "", body)
    return " ".join(body.split())


def cek_relay_email(realm):
    """F1-T36 (ADR-026): email Keycloak lewat relay sungguhan ke tiruan SES, termasuk skenario negatif."""
    print(f"== [{realm}] email lewat relay ADR-026 (STARTTLS, SigV4, kegagalan SES, EMAIL_SEND_FAILED)")
    user = UserUji(realm, "relay", email_terverifikasi=False)
    dari = os.environ.get("RS_KC_SMTP_FROM")
    try:
        ses_mode(200)
        sebelum = daftar_email()
        r = kirim_verifikasi(realm, user)
        periksa(r.status == 204, f"[{realm}] Admin REST send-verify-email sukses lewat relay", f"HTTP {r.status}")
        nama, raw = baca_email(sebelum)
        periksa(raw is not None, f"[{realm}] email verifikasi sampai ke tiruan SES lewat relay (STARTTLS, CA uji)")
        if raw:
            m = email.message_from_string(raw)
            periksa(user.email in (m.get("To") or "") and dari in (m.get("From") or "")
                    and "login-actions/action-token" in raw,
                    f"[{realm}] MIME diteruskan apa adanya: To penerima, From pengirim realm, tautan token aksi di badan")
            j = ses_json(nama) or {}
            periksa(j.get("FromEmailAddress") == dari and j.get("Destination") == {"ToAddresses": [user.email]}
                    and j.get("ConfigurationSetName") == SES_CONFIG_SET and "EndpointId" not in j,
                    f"[{realm}] permintaan SES disusun relay: FromEmailAddress dari daftar izin, Destination dari RCPT, "
                    "ConfigurationSetName eksplisit, tanpa EndpointId (C-01)",
                    str({x: j.get(x) for x in ("FromEmailAddress", "ConfigurationSetName")}))
            periksa((j.get("ConfigurationOverrides") or {}).get("Tracking")
                    == {"ClickTrackingEnabled": "DISABLED", "OpenTrackingEnabled": "DISABLED"},
                    f"[{realm}] pelacakan klik/buka SES dimatikan per pesan (ADR-026 butir 5)")
        periksa(ses_tanda_tangan_buruk() == 0, f"[{realm}] tiruan SES memvalidasi SigV4 relay tanpa penolakan")

        # Jalur Admin REST: SES gagal -> relay 4xx/5xx -> Keycloak HTTP 500, tanpa email (ADR-026 butir 3).
        for status in (503, 429, 400):
            ses_mode(status)
            sebelum = daftar_email()
            r = kirim_verifikasi(realm, user)
            periksa(r.status == 500 and tunggu_tanpa_email_baru(sebelum, 1),
                    f"[{realm}] SES {status}: Admin REST send-verify-email gagal (HTTP 500), tanpa email", f"HTTP {r.status}")
            periksa(user.email not in (r.body or "") and "ref=" not in (r.body or ""),
                    f"[{realm}] galat Admin REST tidak menggemakan alamat atau balasan relay (SES {status})")

        # Alur "lupa password": halaman sama dengan saat sukses; kegagalan hanya di event (ADR-026 butir 8).
        ses_mode(200)
        halaman_sukses = teks_halaman(kirim_lupa_password(realm, user.email))
        ses_mode(503)
        mulai_t = int(time.time() * 1000) - 1000
        r = kirim_lupa_password(realm, user.email)
        periksa(teks_halaman(r) == halaman_sukses and halaman_sukses != "",
                f"[{realm}] lupa password saat SES gagal menampilkan halaman yang sama dengan saat sukses (SRC-364)")
        ev = []
        for _ in range(10):
            ev = [e for e in ADMIN.get(f"{realm}/events?type=SEND_RESET_PASSWORD_ERROR&user={user.id}&max=20")
                  if e.get("time", 0) >= mulai_t]
            if ev:
                break
            time.sleep(0.5)
        periksa(any(e.get("error") == "email_send_failed" for e in ev),
                f"[{realm}] event SEND_RESET_PASSWORD_ERROR dengan galat email_send_failed tercatat (ADR-026 butir 8)",
                str([e.get("error") for e in ev]))
        detail = json.dumps([e.get("details") or {} for e in ev])
        alasan = json.dumps([(e.get("details") or {}).get("reason", "") for e in ev])
        periksa(user.email not in alasan and "action-token" not in detail and "key=" not in detail and "ref=" not in alasan,
                f"[{realm}] detail alasan EMAIL_SEND_FAILED tanpa alamat, token aksi, atau balasan relay (M-35)", alasan)
        print(f"  OBSERVASI [{realm}] kunci detail event EMAIL_SEND_FAILED: "
              f"{sorted({x for e in ev for x in (e.get('details') or {})})}; alasan: {alasan}")

        # Required action Verify Email saat login ketika SES gagal (ADR-026 butir 3, sebelumnya [TIDAK DIKETAHUI]).
        user2 = UserUji(realm, "relaylogin", email_terverifikasi=False)
        sebelum = daftar_email()
        b, _, r = mulai(realm)
        r = kirim_password(b, r, user2.email, user2.password)
        verif = "template: login-verify-email.ftl" in (r.body or "")
        periksa(kode_dari(r, realm) is None and tunggu_tanpa_email_baru(sebelum, 1),
                f"[{realm}] login dengan email belum terverifikasi saat SES gagal: tanpa kode otorisasi dan tanpa email")
        galat = re.findall(r'(?:alert-error|kc-feedback-text|pf-m-danger)[^>]*>\s*([^<]{0,160})', r.body or "")
        print(f"  OBSERVASI [{realm}] Verify Email saat login dan SES gagal: HTTP {r.status}, halaman verifikasi email={verif}, "
              f"teks galat={galat[:2]}")

        # Relay menolak koneksi tanpa STARTTLS dan pengirim di luar daftar izin (Keycloak menerima galat).
        ses_mode(200)
        for ubah, nama_uji in (({"starttls": "false"}, "STARTTLS dimatikan di realm"),
                               ({"from": "penyusup@uji.invalid"}, "pengirim realm di luar daftar izin relay")):
            asli = smtp_sementara(realm, **ubah)
            try:
                sebelum = daftar_email()
                r = kirim_verifikasi(realm, user)
                periksa(r.status == 500 and tunggu_tanpa_email_baru(sebelum, 1),
                        f"[{realm}] {nama_uji}: relay menolak, Admin REST HTTP 500, tanpa email", f"HTTP {r.status}")
            finally:
                pulihkan_smtp_relay(realm, asli)

        # Log relay dan Keycloak: tanpa alamat, subjek, atau token (ADR-005, ADR-010, ADR-026 butir 4).
        log_relay = docker_out("logs", RELAY)
        teks_relay = (log_relay.stdout or "") + (log_relay.stderr or "")
        periksa('"outcome":"sent"' in teks_relay and '"outcome":"failed_temporary"' in teks_relay
                and "from_not_allowed" in teks_relay and "starttls_required" in teks_relay,
                f"[{realm}] log relay mencatat hasil (sent, failed_temporary) dan kelas penolakan")
        bocor = [x for x in (user.email, user2.email, dari, "penyusup", "action-token", "key=eyJ", "Subject")
                 if x and x in teks_relay]
        periksa(not bocor, f"[{realm}] log relay tanpa alamat, subjek, atau token aksi", str(bocor))
        log_kc = docker_out("logs", KC_CONTAINER)
        teks_kc = (log_kc.stdout or "") + (log_kc.stderr or "")
        periksa("action-token" not in teks_kc and "key=eyJ" not in teks_kc,
                f"[{realm}] log Keycloak tanpa token aksi saat pengiriman gagal")
    finally:
        ses_mode(200)


def cek_konsol_akun(realm, user):
    print(f"== [{realm}] konsol akun Keycloak tertutup")
    klien = {c["clientId"]: c for c in ADMIN.get(f"{realm}/clients")}
    periksa(klien.get("account-console", {}).get("enabled") is False, f"[{realm}] klien account-console dinonaktifkan")
    _, _, r = mulai(realm, pkce=True, klien={"client_id": "account-console", "redirect": f"{BASE}/realms/{realm}/account/"})
    periksa(k.Page(r.body).form("kc-form-login") is None and kode_dari(r, realm) is None,
            f"[{realm}] permintaan login ke account-console ditolak (tidak ada formulir login)", f"HTTP {r.status}")
    default = [c["name"] for c in ADMIN.get(f"{realm}/roles/default-roles-{realm}/composites")]
    periksa("manage-account" not in default and "manage-account-links" not in default,
            f"[{realm}] default role tanpa account/manage-account", str(default))
    akun = klien.get("account", {}).get("id")
    efektif = [x["name"] for x in ADMIN.get(f"{realm}/users/{user.id}/role-mappings/clients/{akun}/composite")] if akun else []
    periksa("manage-account" not in efektif, f"[{realm}] user baru tidak memiliki peran manage-account", str(efektif))


BUILTIN_CLIENTS = {"account", "account-console", "admin-cli", "broker", "realm-management", "security-admin-console"}


def _cookie_identitas(b):
    """Baris Set-Cookie KEYCLOAK_IDENTITY terakhir yang diterima browser uji (atribut Max-Age menentukan persisten)."""
    baris = [c for c in b.set_cookie_mentah if c.startswith("KEYCLOAK_IDENTITY=") and not c.startswith("KEYCLOAK_IDENTITY=;")]
    return baris[-1] if baris else ""


def _login_ingat(realm, user, ingat):
    """Login password (+ rememberMe bila `ingat`) lalu OTP. Mengembalikan (browser, verifier, respons password, respons akhir)."""
    b, verifier, r = mulai(realm)
    f = k.Page(r.body).form("kc-form-login")
    isian = {"username": user.email, "password": user.password, "credentialId": ""}
    if ingat:
        isian["rememberMe"] = "on"
    time.sleep(JEDA)
    r_pw = ikuti(b, b.open(f["action"], isian))
    r_akhir = None
    if formulir_f2(realm, r_pw):
        r_akhir = kirim_f2(realm, b, r_pw, kode_f2_benar(realm, user))
    return b, verifier, r_pw, r_akhir


def cek_ingat_perangkat_mati(realm):
    """Realm tanpa rememberMe: halaman login tidak menampilkan kotak 'Ingat perangkat ini' (tampilan tidak berubah)."""
    _, _, r = mulai(realm)
    periksa("rememberMe" not in r.body, f"[{realm}] halaman login tanpa kotak ingat perangkat (rememberMe mati)")


def cek_ingat_perangkat(realm, user):
    """CR-044 (`[USER]` 2026-11-28, T1, ADR-011 butir 7): 'Ingat perangkat ini' hanya membuat cookie SSO Keycloak
    persisten. Batas 30 menit idle / 12 jam mutlak tidak berubah (NFR-SEC-04, AC6), MFA tidak dilewati, dan Keluar
    mengakhiri sesi yang diingat sepenuhnya."""
    print(f"== [{realm}] ingat perangkat: batas sesi, MFA, keluar (CR-044)")
    # 1. MFA tidak dilewati: dengan rememberMe=on password benar tetap berhenti di formulir OTP; tanpa OTP tidak ada kode.
    b, verifier, r_pw, r_akhir = _login_ingat(realm, user, True)
    periksa(kode_dari(r_pw, realm) is None and formulir_f2(realm, r_pw),
            f"[{realm}] rememberMe=on tidak melewati faktor kedua: password benar berhenti di formulir kode")
    code = kode_dari(r_akhir, realm) if r_akhir is not None else None
    if not periksa(code is not None, f"[{realm}] OTP benar menerbitkan kode otorisasi pada login ingat perangkat"):
        return
    ck = _cookie_identitas(b)
    m = re.search(r"Max-Age=(\d+)", ck, flags=re.I)
    maks = SESI[realm][1]
    # Keycloak 26.8.2 mengisi Max-Age cookie SSO dengan batas MUTLAK (43200); batas idle 1800 ditegakkan di sisi server
    # pada sesi yang sama (ssoSessionIdleTimeoutRememberMe, diperiksa di cek_konfigurasi).
    periksa(m is not None and 0 < int(m.group(1)) <= maks,
            f"[{realm}] cookie SSO persisten dengan Max-Age <= batas mutlak {maks} detik (tidak lebih lama dari ADR-011 butir 7)", ck.split(";", 1)[-1][:120])
    t = tukar_kode(realm, code, verifier)
    if not periksa(t.status == 200 and "refresh_token" in (t.json() or {}), f"[{realm}] penukaran kode login ingat perangkat berhasil", f"HTTP {t.status}"):
        return
    tok = t.json()
    sesi = [x for x in ADMIN.get(f"{realm}/users/{user.id}/sessions") if x.get("rememberMe") is True]
    periksa(len(sesi) == 1, f"[{realm}] sesi Keycloak tercatat rememberMe=true", str(len(sesi)))
    if sesi:
        durasi = (sesi[0].get("lastAccess", 0) - sesi[0].get("start", 0)) / 1000
        periksa(durasi < 60, f"[{realm}] sesi baru dimulai (kontrol waktu uji)", str(durasi))
    # 1b. Cookie KEYCLOAK_REMEMBER_ME (nama pengguna = email HR) ikut persisten; dibiarkan sesuai pilihan user (B, KEPUTUSAN-506)
    # tetapi atributnya dikunci di sini: HttpOnly, Secure, terbatas ke path realm, dan lamanya tercatat.
    rm = [c for c in b.set_cookie_mentah if c.startswith("KEYCLOAK_REMEMBER_ME=") and not c.startswith("KEYCLOAK_REMEMBER_ME=;")]
    if periksa(len(rm) >= 1, f"[{realm}] login dengan rememberMe menetapkan cookie KEYCLOAK_REMEMBER_ME"):
        rc = rm[-1]
        ma = re.search(r"Max-Age=(\d+)", rc, flags=re.I)
        periksa("HttpOnly" in rc and "Secure" in rc and f"Path=/realms/{realm}/" in rc,
                f"[{realm}] KEYCLOAK_REMEMBER_ME: HttpOnly, Secure, Path=/realms/{realm}/", rc.split(";", 1)[-1][:140])
        periksa(ma is not None and int(ma.group(1)) > 0,
                f"[{realm}] KEYCLOAK_REMEMBER_ME persisten (Max-Age tercatat; mengisi ulang email HR di komputer bersama, KEPUTUSAN-506)",
                rc.split(";", 1)[-1][:140])
    # 2. Tanpa rememberMe: cookie SSO tetap cookie sesi (tanpa Max-Age), jadi ciri persisten memang berasal dari kotak itu.
    b2, v2, rp2, ra2 = _login_ingat(realm, user, False)
    c2 = kode_dari(ra2, realm) if ra2 is not None else None
    ck2 = _cookie_identitas(b2)
    periksa(c2 is not None and ck2 != "" and re.search(r"Max-Age=", ck2, flags=re.I) is None,
            f"[{realm}] tanpa rememberMe cookie SSO tanpa Max-Age (cookie sesi, hilang saat peramban ditutup)", ck2.split(";", 1)[-1][:120])
    # 3. Keluar (jalur BFF: POST end_session_endpoint dengan Basic klien + refresh_token, 204) mengakhiri sesi yang diingat.
    kl = KLIEN[realm]
    basic = base64.b64encode(f"{urllib.parse.quote(kl['client_id'], safe='')}:{urllib.parse.quote(kl['secret'], safe='')}".encode()).decode()
    lo = k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/logout",
                   form={"refresh_token": tok["refresh_token"]}, headers={"Authorization": "Basic " + basic})
    periksa(lo.status == 204, f"[{realm}] Keluar (jalur BFF) berhasil 204 untuk sesi ingat perangkat", f"HTTP {lo.status}")
    sisa = [x for x in ADMIN.get(f"{realm}/users/{user.id}/sessions") if x.get("rememberMe") is True]
    periksa(not sisa, f"[{realm}] sesi ingat perangkat hilang dari daftar sesi user setelah Keluar", str(len(sisa)))
    rr = segarkan(realm, tok["refresh_token"])
    periksa(rr.status == 400 and (rr.json() or {}).get("error") == "invalid_grant",
            f"[{realm}] token penyegar sesi yang diingat ditolak setelah Keluar", f"HTTP {rr.status}")
    # 3b. Nasib KEYCLOAK_REMEMBER_ME setelah Keluar jalur BFF: back-channel tidak dapat menghapus cookie di peramban, jadi
    # tidak ada Set-Cookie penghapusan dan cookie tetap di peramban (email terisi lagi di halaman masuk). Diuji apa adanya.
    hapus = [c for c in b.set_cookie_mentah if re.match(r"KEYCLOAK_REMEMBER_ME=;|KEYCLOAK_REMEMBER_ME=[^;]*;.*Max-Age=0", c)]
    periksa(not hapus and any(n == "KEYCLOAK_REMEMBER_ME" for (_, n) in b.cookies),
            f"[{realm}] KEYCLOAK_REMEMBER_ME tidak dihapus oleh Keluar jalur BFF (tetap di peramban, KEPUTUSAN-506)", str(len(hapus)))
    # 4. Cookie SSO lama di peramban yang sama tidak lagi memberi masuk: formulir login muncul, bukan kode otorisasi.
    _, _, r_ulang = mulai(realm, browser=b)
    periksa(kode_dari(r_ulang, realm) is None and k.Page(r_ulang.body).form("kc-form-login") is not None,
            f"[{realm}] setelah Keluar, cookie SSO yang diingat tidak memberi masuk tanpa kredensial (SSO berakhir)")
    # Bersihkan sesi pembanding tanpa rememberMe.
    ADMIN.call("POST", f"{realm}/users/{user.id}/logout")


def cek_drift(realm):
    """Impor keycloak-config-cli hanya menimpa yang ada di JSON; klien/IdP tambahan buatan manual tidak
    terhapus, sehingga keberadaannya dideteksi di sini."""
    print(f"== [{realm}] deteksi drift (klien dan IdP di luar konfigurasi)")
    berkas = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "realms", f"{realm}.json")
    with open(berkas, encoding="utf-8") as fh:
        dikelola = {c["clientId"] for c in json.load(fh).get("clients", [])} | BUILTIN_CLIENTS
    ada = {c["clientId"] for c in ADMIN.get(f"{realm}/clients")}
    periksa(ada <= dikelola, f"[{realm}] tidak ada klien di luar konfigurasi", str(sorted(ada - dikelola)))
    idp = ADMIN.get(f"{realm}/identity-provider/instances")
    periksa(idp == [], f"[{realm}] tidak ada identity provider", str([i.get("alias") for i in idp]))


PEMBACA = "rs-backend-event-reader"


def cek_pembaca_event(realm):
    """F1-T34 (ADR-011 butir 10): klien layanan pengambil event berhak minimum, dan bentuk event yang
    dipetakan backend (crates rs-backend modul identity) sama dengan Keycloak sungguhan."""
    print(f"== [{realm}] klien pembaca event rs-backend worker (F1-T34)")
    klien = {c["clientId"]: c for c in ADMIN.get(f"{realm}/clients")}
    c = klien.get(PEMBACA)
    if not periksa(c is not None, f"[{realm}] klien {PEMBACA} ada"):
        return
    periksa(c.get("publicClient") is False and c.get("serviceAccountsEnabled") is True
            and c.get("standardFlowEnabled") is False and c.get("implicitFlowEnabled") is False
            and c.get("directAccessGrantsEnabled") is False and c.get("fullScopeAllowed") is False
            and not c.get("redirectUris"),
            f"[{realm}] {PEMBACA}: rahasia, hanya client credentials, tanpa redirect, fullScopeAllowed mati")
    cakupan = sorted(x["name"] for x in ADMIN.get(f"{realm}/clients/{c['id']}/default-client-scopes"))
    opsional = ADMIN.get(f"{realm}/clients/{c['id']}/optional-client-scopes")
    periksa("kc-admin-api" in cakupan and not ({"profile", "email", "address", "phone", "roles"} & set(cakupan)) and opsional == [],
            f"[{realm}] {PEMBACA}: cakupan kc-admin-api (audience Admin REST 26.8.2), tanpa cakupan data pribadi", str(cakupan))
    nama_env = f"RS_KC_EVENT_READER_{realm.upper()}_SECRET"
    rahasia = os.environ.get(nama_env)
    s = ADMIN.get(f"{realm}/clients/{c['id']}/client-secret")
    periksa(rahasia and s.get("value") == rahasia, f"[{realm}] {PEMBACA}: secret berasal dari variabel lingkungan saat penerapan")
    rm = ADMIN.get(f"{realm}/clients?clientId=realm-management")
    sa = ADMIN.get(f"{realm}/clients/{c['id']}/service-account-user")
    efektif = sorted(x["name"] for x in ADMIN.get(f"{realm}/users/{sa['id']}/role-mappings/clients/{rm[0]['id']}/composite"))
    periksa(efektif == ["view-events"], f"[{realm}] service account hanya realm-management/view-events", str(efektif))
    peta = sorted(x["name"] for x in ADMIN.get(f"{realm}/clients/{c['id']}/scope-mappings/clients/{rm[0]['id']}"))
    periksa(peta == ["view-events"], f"[{realm}] cakupan peran token klien hanya view-events", str(peta))

    r = k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/token",
                  form={"grant_type": "client_credentials", "client_id": PEMBACA, "client_secret": rahasia or ""})
    if not periksa(r.status == 200, f"[{realm}] token client credentials terbit", f"HTTP {r.status}"):
        return
    h = {"Authorization": "Bearer " + r.json()["access_token"]}

    def status(metode, path):
        return k.request(metode, f"{BASE}/admin/realms/{path}", headers=h).status

    awal = int(time.time() * 1000) - 300_000
    surel = f"t34-{secrets.token_hex(4)}@uji.invalid"
    b, _, r0 = mulai(realm)
    kirim_password(b, r0, surel, "Salah-" + secrets.token_hex(4))
    r = k.request("GET", f"{BASE}/admin/realms/{realm}/events?type=LOGIN_ERROR&direction=asc&first=0&max=500&dateFrom={awal}", headers=h)
    ev = [e for e in (r.json() or []) if (e.get("details") or {}).get("username") == surel] if r.status == 200 else []
    e0 = ev[0] if len(ev) == 1 else {}
    periksa(r.status == 200 and len(ev) == 1 and e0.get("error") == "user_not_found" and "userId" not in e0
            and isinstance(e0.get("time"), int) and len(e0.get("id", "")) == 36 and e0.get("ipAddress")
            and e0.get("clientId") == KLIEN[realm]["client_id"],
            f"[{realm}] pembaca event: LOGIN_ERROR email tak terdaftar berbentuk yang dipetakan backend "
            "(id UUID, time ms, error user_not_found, tanpa userId, details.username = email)", f"HTTP {r.status}, {len(ev)} event")
    lain = "admin" if realm == "pasien" else "pasien"
    hasil = {p: status(m, q) for p, (m, q) in {
        "users": ("GET", f"{realm}/users"), "clients": ("GET", f"{realm}/clients"),
        "hapus-event": ("DELETE", f"{realm}/events"), "event-realm-lain": ("GET", f"{lain}/events")}.items()}
    periksa(all(v == 403 for v in hasil.values()),
            f"[{realm}] pembaca event tidak dapat membaca user/klien, menghapus event, atau membaca realm lain", str(hasil))
    periksa(status("GET", f"{realm}/events?type=TIDAK_ADA") == 500,
            f"[{realm}] type event tak dikenal dijawab 500 (daftar type backend wajib persis nama EventType)")


PENGELOLA = "rs-backend-admin-manager"


def cek_pengelola_admin(realm):
    """F1-T65 (US-208 AC1, AC4; ADR-011): klien layanan pengelola pengguna admin berhak minimum, dan siklus yang
    dipakai backend (apps/rs-backend modul identity, keycloak.rs) berjalan di Keycloak sungguhan: buat pengguna
    tanpa kredensial (201 + Location), undangan execute-actions-email lifespan 86400 berisi tautan token aksi,
    aktivasi lewat tautan (verifikasi email, TOTP, password), tautan yang sudah dipakai ditolak, login wajib OTP,
    nonaktifkan + akhiri sesi, hapus."""
    print(f"== [{realm}] klien pengelola pengguna admin rs-backend (F1-T65)")
    klien = {c["clientId"]: c for c in ADMIN.get(f"{realm}/clients")}
    c = klien.get(PENGELOLA)
    if realm != "admin":
        periksa(c is None, f"[{realm}] klien {PENGELOLA} hanya ada di realm admin")
        return
    if not periksa(c is not None, f"[{realm}] klien {PENGELOLA} ada"):
        return
    periksa(c.get("publicClient") is False and c.get("serviceAccountsEnabled") is True
            and c.get("standardFlowEnabled") is False and c.get("implicitFlowEnabled") is False
            and c.get("directAccessGrantsEnabled") is False and c.get("fullScopeAllowed") is False
            and not c.get("redirectUris"),
            f"[{realm}] {PENGELOLA}: rahasia, hanya client credentials, tanpa redirect, fullScopeAllowed mati")
    cakupan = sorted(x["name"] for x in ADMIN.get(f"{realm}/clients/{c['id']}/default-client-scopes"))
    # `service_account` ditambahkan Keycloak otomatis untuk klien service account (klaim client_id, tanpa data pribadi).
    periksa(set(cakupan) - {"service_account"} == {"kc-admin-api"},
            f"[{realm}] {PENGELOLA}: hanya cakupan kc-admin-api (+ service_account bawaan)", str(cakupan))
    rahasia = os.environ.get("RS_KC_ADMIN_MANAGER_SECRET")
    s = ADMIN.get(f"{realm}/clients/{c['id']}/client-secret")
    periksa(rahasia and s.get("value") == rahasia, f"[{realm}] {PENGELOLA}: secret berasal dari variabel lingkungan saat penerapan")
    rm = ADMIN.get(f"{realm}/clients?clientId=realm-management")
    sa = ADMIN.get(f"{realm}/clients/{c['id']}/service-account-user")
    efektif = sorted(x["name"] for x in ADMIN.get(f"{realm}/users/{sa['id']}/role-mappings/clients/{rm[0]['id']}/composite"))
    # manage-users di Keycloak 26.8.2 tidak komposit; query-* boleh muncul bila Keycloak menambahkannya.
    periksa(efektif == ["manage-users"], f"[{realm}] service account hanya realm-management/manage-users", str(efektif))
    realm_roles = sorted(x["name"] for x in ADMIN.get(f"{realm}/users/{sa['id']}/role-mappings/realm"))
    peta = sorted(x["name"] for x in ADMIN.get(f"{realm}/clients/{c['id']}/scope-mappings/clients/{rm[0]['id']}"))
    periksa(peta == ["manage-users"], f"[{realm}] cakupan peran token klien hanya manage-users", str(peta))

    r = k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/token",
                  form={"grant_type": "client_credentials", "client_id": PENGELOLA, "client_secret": rahasia or ""})
    if not periksa(r.status == 200, f"[{realm}] token client credentials pengelola terbit", f"HTTP {r.status}"):
        return
    h = {"Authorization": "Bearer " + r.json()["access_token"]}

    def panggil(metode, path, body=None):
        return k.request(metode, f"{BASE}/admin/realms/{path}", headers=h, data=body)

    asli = smtp_ke_penangkap(realm)
    uid = None
    try:
        surel = f"t65-{secrets.token_hex(4)}@uji.invalid"
        r = panggil("POST", f"{realm}/users", {"username": surel, "email": surel, "enabled": True, "emailVerified": False})
        lokasi = r.location or ""
        periksa(r.status == 201 and "/users/" in lokasi, f"[{realm}] pengelola membuat pengguna admin (201 + Location)", f"HTTP {r.status}")
        if r.status != 201:
            return
        uid = lokasi.rsplit("/", 1)[1]
        USER_UJI.append((realm, uid))
        r = panggil("POST", f"{realm}/users", {"username": surel, "email": surel, "enabled": True})
        periksa(r.status == 409, f"[{realm}] email yang sama ditolak 409 (dipetakan backend ke already_registered)", f"HTTP {r.status}")
        creds = ADMIN.get(f"{realm}/users/{uid}/credentials")
        periksa(creds == [], f"[{realm}] pengguna baru tanpa kredensial (tidak dapat masuk sebelum aktivasi)", str(creds))

        # Hak minimum: tidak dapat membaca klien, memetakan peran realm-management, impersonasi, atau realm lain.
        manage_realm = [x for x in ADMIN.get(f"{realm}/clients/{rm[0]['id']}/roles") if x["name"] == "manage-realm"]
        hasil = {
            "baca-klien": panggil("GET", f"{realm}/clients").status,
            "peta-manage-realm": panggil("POST", f"{realm}/users/{uid}/role-mappings/clients/{rm[0]['id']}", manage_realm).status,
            "peta-manage-users-ke-diri": panggil("POST", f"{realm}/users/{sa['id']}/role-mappings/clients/{rm[0]['id']}",
                                                 [x for x in ADMIN.get(f"{realm}/clients/{rm[0]['id']}/roles") if x["name"] == "manage-clients"]).status,
            "impersonasi": panggil("POST", f"{realm}/users/{uid}/impersonation").status,
            "realm-pasien": panggil("GET", "pasien/users").status,
            "baca-event": panggil("GET", f"{realm}/events").status,
        }
        periksa(all(v == 403 for v in hasil.values()),
                f"[{realm}] pengelola tidak dapat membaca klien, memetakan peran admin Keycloak, impersonasi, membaca event, atau realm lain",
                str(hasil))
        periksa(realm_roles == ["default-roles-admin"] or realm_roles == [],
                f"[{realm}] service account tanpa peran realm tambahan", str(realm_roles))

        sebelum = daftar_email()
        r = panggil("PUT", f"{realm}/users/{uid}/execute-actions-email?lifespan=86400",
                    ["VERIFY_EMAIL", "UPDATE_PASSWORD", "CONFIGURE_TOTP"])
        periksa(r.status == 204, f"[{realm}] undangan execute-actions-email lifespan 86400 diterima (204)", f"HTTP {r.status}")
        nama, raw = baca_email(sebelum)
        link = tautan_atur_ulang(raw) if raw else None
        periksa(link is not None, f"[{realm}] email undangan terkirim dan memuat tautan token aksi")
        if raw:
            teks = raw.replace("=\n", "")
            periksa("1 day" in teks or "1440" in teks or "24 jam" in teks or "1 hari" in teks or "24" in teks,
                    f"[{realm}] email undangan menyebut masa berlaku 24 jam")
        if not link:
            return
        user = UserUji.__new__(UserUji)
        user.realm, user.email, user.otp_key, user.recovery, user._dipakai = realm, surel, None, [], set()
        user.password = "Aktivasi-" + secrets.token_urlsafe(12)
        b = k.Browser(BASE)
        r = ikuti(b, b.open(link))
        for _ in range(8):
            p = k.Page(r.body)
            tautan = [hh for _, hh in p.links if "action-token" in (hh or "")]
            if p.form("kc-totp-settings-form"):
                r = daftar_mfa(b, r, user)
            elif p.form("kc-recovery-codes-settings-form"):
                r = simpan_kode_pemulihan(b, r, user)
            elif p.form("kc-passwd-update-form"):
                f = p.form("kc-passwd-update-form")
                time.sleep(JEDA)
                r = ikuti(b, b.open(f["action"], dict(f["inputs"], **{"password-new": user.password, "password-confirm": user.password})))
            elif tautan:
                r = ikuti(b, b.open(html.unescape(tautan[0])))
            else:
                break
        info = ADMIN.get(f"{realm}/users/{uid}")
        jenis = sorted(x["type"] for x in ADMIN.get(f"{realm}/users/{uid}/credentials"))
        periksa(info.get("emailVerified") is True and "otp" in jenis and "password" in jenis and not info.get("requiredActions"),
                f"[{realm}] aktivasi lewat tautan: email terverifikasi, password dan TOTP terdaftar, tanpa required action tersisa",
                f"{jenis} {info.get('requiredActions')} emailVerified={info.get('emailVerified')}")
        r = ikuti(k.Browser(BASE), k.Browser(BASE).open(link))
        p = k.Page(r.body)
        periksa(p.form("kc-passwd-update-form") is None and p.form("kc-totp-settings-form") is None
                and not [hh for _, hh in p.links if "action-token" in (hh or "")],
                f"[{realm}] tautan undangan yang sudah dipakai ditolak (sekali pakai)")
        if "otp" in jenis:
            b3, verifier, r3 = mulai(realm)
            r3 = kirim_password(b3, r3, surel, user.password)
            periksa(k.Page(r3.body).form("kc-otp-login-form") is not None and kode_dari(r3, realm) is None,
                    f"[{realm}] admin yang baru aktif wajib OTP saat masuk")
            r3 = kirim_otp(b3, r3, user.otp())
            periksa(kode_dari(r3, realm) is not None, f"[{realm}] admin yang baru aktif dapat masuk dengan password + OTP")

        r = panggil("PUT", f"{realm}/users/{uid}", {"enabled": False})
        periksa(r.status == 204 and ADMIN.get(f"{realm}/users/{uid}").get("enabled") is False,
                f"[{realm}] pengelola menonaktifkan pengguna (204)", f"HTTP {r.status}")
        r = panggil("POST", f"{realm}/users/{uid}/logout")
        periksa(r.status == 204 and ADMIN.get(f"{realm}/users/{uid}/sessions") == [],
                f"[{realm}] pengelola mengakhiri semua sesi pengguna (204)", f"HTTP {r.status}")
        if "otp" in jenis:
            b4, _, r4 = mulai(realm)
            r4 = kirim_password(b4, r4, surel, user.password)
            periksa(kode_dari(r4, realm) is None and k.Page(r4.body).form("kc-otp-login-form") is None,
                    f"[{realm}] pengguna nonaktif tidak dapat masuk")
        r = panggil("DELETE", f"{realm}/users/{uid}")
        periksa(r.status == 204, f"[{realm}] pengelola menghapus pengguna (kompensasi, 204)", f"HTTP {r.status}")
        r = panggil("DELETE", f"{realm}/users/{uid}")
        periksa(r.status == 404, f"[{realm}] hapus ulang dijawab 404 (backend menganggap sukses)", f"HTTP {r.status}")
    finally:
        pulihkan_smtp(realm, asli)


def cek_pasca_kunci():
    """US-103 AC3 (revisi, KEPUTUSAN-285): perilaku penguncian Keycloak 26.8.2 SETELAH masa kunci berakhir
    (SRC-525). Hitungan gagal hanya kembali nol setelah login berhasil atau Failure Reset Time 12 jam, sehingga
    satu gagal setelah kunci berakhir langsung mengunci lagi. Diuji di realm uji sementara dengan Wait
    Increment/Max Wait pendek; parameter lain disalin dari realm `pasien`."""
    print("== [uji] penguncian pasca-kunci (US-103 AC3, KEPUTUSAN-285; realm uji sementara)")
    nama = f"t31-kunci-{secrets.token_hex(3)}"
    sumber = ADMIN.get("pasien")
    tunggu = 4
    rep = {x: sumber[x] for x in ("bruteForceProtected", "permanentLockout", "maxTemporaryLockouts", "bruteForceStrategy",
                                  "failureFactor", "maxDeltaTimeSeconds", "quickLoginCheckMilliSeconds", "minimumQuickLoginWaitSeconds")}
    rep.update({"realm": nama, "enabled": True, "waitIncrementSeconds": tunggu, "maxFailureWaitSeconds": tunggu})
    r = ADMIN.call("POST", "", rep)
    if not periksa(r.status == 201, "[uji] realm uji pasca-kunci dibuat", f"HTTP {r.status}"):
        return
    try:
        redirect = "http://127.0.0.1/uji-callback"
        ADMIN.call("POST", f"{nama}/clients", {"clientId": "uji", "publicClient": True, "standardFlowEnabled": True,
                                                "directAccessGrantsEnabled": False, "redirectUris": [redirect]})
        # Profil bawaan realm baru mewajibkan nama depan/belakang (Verify Profile); tidak relevan di sini.
        vp = ADMIN.get(f"{nama}/authentication/required-actions/VERIFY_PROFILE")
        ADMIN.call("PUT", f"{nama}/authentication/required-actions/VERIFY_PROFILE", dict(vp, enabled=False))
        kl = {"client_id": "uji", "redirect": redirect}
        user = UserUji(nama, "pascakunci")

        def coba(password):
            b, _, r = mulai(nama, klien=kl)
            r = kirim_password(b, r, user.email, password)
            return r.status in (302, 303) and (r.location or "").startswith(redirect) and "code=" in r.location

        def status():
            return ADMIN.get(f"{nama}/attack-detection/brute-force/users/{user.id}")

        for _ in range(5):
            coba("Salah-" + secrets.token_hex(4))
        periksa(status().get("disabled") is True, "[uji] 5 gagal mengunci akun")
        time.sleep(tunggu + 1.5)
        periksa(status().get("disabled") is False, "[uji] kunci berakhir setelah Max Wait")
        coba("Salah-" + secrets.token_hex(4))
        st = status()
        periksa(st.get("disabled") is True and st.get("numFailures") == 6,
                "[uji] satu gagal setelah kunci berakhir langsung mengunci lagi; hitungan tidak direset (KEPUTUSAN-285)", str(st))
        time.sleep(tunggu + 1.5)
        periksa(coba(user.password) and status().get("numFailures") == 0,
                "[uji] login berhasil setelah kunci berakhir mereset hitungan ke 0")
        coba("Salah-" + secrets.token_hex(4))
        periksa(status().get("disabled") is False, "[uji] setelah hitungan direset, satu gagal tidak mengunci")
    finally:
        ADMIN.call("DELETE", nama)


PEKERJA_IDP = "rs-backend-idp-worker"

# Pola ID yang diterima worker untuk path (apps/rs-backend modul identity, keycloak.rs `valid_user_id`).
POLA_ID_AMAN = re.compile(r"^[A-Za-z0-9_-]{1,64}$")
# Pola clientId yang dibawa ke potret (idp_worker_client.rs `safe_client_id`).
POLA_KLIEN_AMAN = re.compile(r"^[A-Za-z0-9._:-]{1,255}$")


def cek_sesi_aktif_pekerja(realm, panggil, uid, sid):
    """US-110 (TD-700, ADR-030 amandemen 2026-12-13): kontrak Keycloak sungguhan untuk job `idp_list_sessions` dan
    `idp_end_session` dengan token worker IdP (manage-users saja). Worker membaca `GET users/{id}/sessions` menjadi
    potret (idp_worker_client.rs `session_details`: `id`, `ipAddress`, `start`/`lastAccess` milidetik epoch, `clients`
    peta ID internal -> clientId) dan mengakhiri sesi lewat `DELETE sessions/{id}` (`delete_session`: 204; sesi tidak ada
    = 404 dianggap sudah berakhir). Nilai alamat IP tidak dicetak. Dijalankan untuk realm `pasien` (aplikasi pasien) dan
    `admin` (US-110 bagian Back Office, migrasi 20261225430000; TD-1964)."""
    periksa(sid is not None and POLA_ID_AMAN.match(sid) is not None,
            f"[{realm}] klaim sid token {KLIEN[realm]['client_id']} berbentuk ID aman untuk path worker", str(sid is not None))
    r = panggil("GET", f"{realm}/users/{uid}/sessions")
    sesi = r.json() if r.status == 200 else []
    periksa(r.status == 200 and isinstance(sesi, list), f"[{realm}] worker membaca sesi pengguna (200, daftar)", f"HTTP {r.status}")
    milik = [s for s in sesi if s.get("id") == sid]
    if not periksa(len(milik) == 1, f"[{realm}] daftar sesi worker memuat sesi token (id = sid)", str(len(milik))):
        return
    s = milik[0]
    ip = s.get("ipAddress")
    periksa(isinstance(ip, str) and 1 <= len(ip) <= 64,
            f"[{realm}] sesi memuat ipAddress 1..64 karakter (kolom ck_idp_session_list_entry_ip_address)")
    sekarang_ms = int(time.time() * 1000)
    periksa(isinstance(s.get("start"), int) and isinstance(s.get("lastAccess"), int)
            and 0 < s["start"] <= s["lastAccess"] <= sekarang_ms + 60_000,
            f"[{realm}] start dan lastAccess milidetik epoch (start <= lastAccess <= sekarang)",
            f"{type(s.get('start')).__name__}/{type(s.get('lastAccess')).__name__}")
    klien = s.get("clients")
    periksa(isinstance(klien, dict) and KLIEN[realm]["client_id"] in klien.values()
            and all(POLA_KLIEN_AMAN.match(v or "") for v in klien.values()),
            f"[{realm}] clients = peta ID internal -> clientId, memuat {KLIEN[realm]['client_id']}",
            str(sorted((klien or {}).values()) if isinstance(klien, dict) else type(klien).__name__))
    periksa(all(x not in s for x in ("token", "access_token", "refresh_token")),
            f"[{realm}] representasi sesi tanpa token", str(sorted(s)))

    # Sesi yang tidak ada: 404 (worker menganggap sesi sudah berakhir); realm lain ditolak hak (403).
    r = panggil("DELETE", f"{realm}/sessions/{uuid.uuid4()}")
    periksa(r.status == 404, f"[{realm}] worker: DELETE sessions/<tidak ada> = 404", f"HTTP {r.status}")
    for lain in (x for x in ("pasien", "korporat", "admin", "nakes") if x != realm):
        r = panggil("DELETE", f"{lain}/sessions/{sid}")
        periksa(r.status == 403, f"[{realm}] worker realm {realm} tidak dapat mengakhiri sesi di realm {lain} (403)",
                f"HTTP {r.status}")
    periksa(len([x for x in ADMIN.get(f"{realm}/users/{uid}/sessions") if x.get("id") == sid]) == 1,
            f"[{realm}] percobaan gagal tidak mengakhiri sesi token")

    # Pengakhiran satu sesi (job idp_end_session).
    r = panggil("DELETE", f"{realm}/sessions/{sid}")
    periksa(r.status == 204, f"[{realm}] worker mengakhiri satu sesi lewat DELETE sessions/<sid> (204)", f"HTTP {r.status}")
    sisa = [x for x in ADMIN.get(f"{realm}/users/{uid}/sessions") if x.get("id") == sid]
    periksa(sisa == [], f"[{realm}] sesi yang diakhiri hilang dari daftar sesi pengguna", str(len(sisa)))
    r = panggil("DELETE", f"{realm}/sessions/{sid}")
    periksa(r.status == 404, f"[{realm}] mengakhiri ulang sesi yang sama = 404 (idempoten di worker)", f"HTTP {r.status}")


# TD-1920: job Rust `idp_list_sessions`/`idp_end_session` dijalankan terhadap Keycloak run ini (bukan tiruan Admin REST).
# Dinyalakan scripts/keycloak-check.sh ephemeral (KC_CHECK_RUST_SESI=1); test Rust bergerbang RS_KC_E2E_BASE_URL dan
# mencetak penanda yang sama dengan RAN_MARKER di apps/rs-backend/tests/identity_session_keycloak.rs.
RUST_SESI = os.environ.get("KC_CHECK_RUST_SESI") == "1"
PENANDA_RUST_SESI = "TD-1920: job sesi IdP lulus terhadap Keycloak sungguhan"


def cek_job_sesi_rust(realm, uid, user, sid):
    """TD-1920: siapkan sesi kedua pengguna uji dan satu sesi pengguna lain, jalankan test Rust
    `identity_session_keycloak` (PostgreSQL sekali pakai lewat scripts/db-ephemeral.sh, worker IdP sungguhan dengan secret
    klien worker run ini), lalu periksa sisi Keycloak secara mandiri: sesi lain hilang, "Sesi ini" dan sesi pengguna lain
    tetap hidup. Secret dan token tidak dicetak."""
    if not RUST_SESI:
        print(f"  INFO [{realm}] TD-1920 job sesi Rust: hanya mode ephemeral (KC_CHECK_RUST_SESI=1)")
        return
    lain = sesi_aktif(realm, user)
    sid_lain = klaim(lain["access_token"]).get("sid") if lain else None
    if not periksa(bool(sid_lain) and sid_lain != sid and POLA_ID_AMAN.match(sid_lain or "") is not None,
                   f"[{realm}] TD-1920: sesi kedua pengguna uji terbit (sid berbeda)"):
        return
    asing = UserUji(realm, "td1920")
    tok_asing = login_mfa_lengkap(realm, asing)
    sid_asing = klaim(tok_asing["access_token"]).get("sid") if tok_asing else None
    if not periksa(bool(sid_asing), f"[{realm}] TD-1920: sesi pengguna lain terbit"):
        return
    env_rust = dict(os.environ, SQLX_OFFLINE="true", RS_KC_E2E_BASE_URL=BASE,
                    RS_KC_E2E_IDP_WORKER_SECRET=os.environ.get(f"RS_KC_IDP_WORKER_{realm.upper()}_SECRET") or "",
                    RS_KC_E2E_SUBJECT=uid, RS_KC_E2E_CURRENT_SESSION=sid, RS_KC_E2E_OTHER_SESSION=sid_lain,
                    RS_KC_E2E_FOREIGN_SESSION=sid_asing)
    print(f"== [{realm}] TD-1920: test Rust identity_session_keycloak (db-ephemeral + cargo test)")
    r = subprocess.run(["bash", "scripts/db-ephemeral.sh", "cargo", "test", "--quiet", "--locked", "-p", "rs-backend",
                        "--test", "identity_session_keycloak", "--", "--nocapture", "--test-threads=1"],
                       env=env_rust, capture_output=True, text=True, timeout=3600)
    if not periksa(r.returncode == 0 and PENANDA_RUST_SESI in r.stdout,
                   f"[{realm}] TD-1920: test Rust job idp_list_sessions/idp_end_session lulus dan benar-benar berjalan (penanda tercetak)",
                   f"exit {r.returncode}"):
        for baris in (r.stdout + "\n" + r.stderr).strip().splitlines()[-40:]:
            print(f"    {baris}")
    sesi = [x.get("id") for x in ADMIN.get(f"{realm}/users/{uid}/sessions")]
    periksa(sid_lain not in sesi, f"[{realm}] TD-1920: sesi yang diakhiri job idp_end_session hilang dari Keycloak")
    periksa(sid in sesi, f"[{realm}] TD-1920: \"Sesi ini\" tetap hidup di Keycloak")
    sesi_asing = [x.get("id") for x in ADMIN.get(f"{realm}/users/{asing.id}/sessions")]
    periksa(sid_asing in sesi_asing,
            f"[{realm}] TD-1920: sesi pengguna lain tidak diakhiri (niat ditolak session_not_listed)")


def cek_pekerja_idp(realm):
    """ADR-030 langkah 4 (CR-026, F1-T50): klien worker IdP realm korporat dan pasien berhak minimum; atribut user profile
    `rs_intent_id` hanya Admin dan tidak masuk token; siklus job IdP (apps/rs-backend modul identity,
    idp_worker_client.rs) berjalan di Keycloak sungguhan: buat pengguna tanpa kredensial beratribut, cari menurut
    atribut, baca kredensial, email aksi, nonaktifkan, akhiri sesi, hapus. Admin event setiap panggilan dicatat
    (operationType/resourcePath/authDetails.clientId DIAMATI, dicetak untuk docs, ADR-030 butir 9)."""
    print(f"== [{realm}] klien worker IdP rs-backend (ADR-030)")
    klien = {c["clientId"]: c for c in ADMIN.get(f"{realm}/clients")}
    c = klien.get(PEKERJA_IDP)
    # US-208 TD-102 (ADR-030 langkah 5): realm admin ikut disediakan worker (undangan dan penonaktifan admin).
    if realm not in ("korporat", "pasien", "admin", "nakes"):
        periksa(c is None, f"[{realm}] klien {PEKERJA_IDP} hanya ada di realm korporat, pasien, admin, dan nakes")
        return
    if not periksa(c is not None, f"[{realm}] klien {PEKERJA_IDP} ada"):
        return
    periksa(c.get("publicClient") is False and c.get("serviceAccountsEnabled") is True
            and c.get("standardFlowEnabled") is False and c.get("implicitFlowEnabled") is False
            and c.get("directAccessGrantsEnabled") is False and c.get("fullScopeAllowed") is False
            and not c.get("redirectUris"),
            f"[{realm}] {PEKERJA_IDP}: rahasia, hanya client credentials, tanpa redirect, fullScopeAllowed mati")
    cakupan = sorted(x["name"] for x in ADMIN.get(f"{realm}/clients/{c['id']}/default-client-scopes"))
    periksa(set(cakupan) - {"service_account"} == {"kc-admin-api"},
            f"[{realm}] {PEKERJA_IDP}: hanya cakupan kc-admin-api (+ service_account bawaan)", str(cakupan))
    rahasia = os.environ.get(f"RS_KC_IDP_WORKER_{realm.upper()}_SECRET")
    s = ADMIN.get(f"{realm}/clients/{c['id']}/client-secret")
    periksa(rahasia and s.get("value") == rahasia, f"[{realm}] {PEKERJA_IDP}: secret berasal dari variabel lingkungan saat penerapan")
    rm = ADMIN.get(f"{realm}/clients?clientId=realm-management")
    sa = ADMIN.get(f"{realm}/clients/{c['id']}/service-account-user")
    efektif = sorted(x["name"] for x in ADMIN.get(f"{realm}/users/{sa['id']}/role-mappings/clients/{rm[0]['id']}/composite"))
    periksa(efektif == ["manage-users"], f"[{realm}] service account worker IdP hanya realm-management/manage-users", str(efektif))
    peta = sorted(x["name"] for x in ADMIN.get(f"{realm}/clients/{c['id']}/scope-mappings/clients/{rm[0]['id']}"))
    periksa(peta == ["manage-users"], f"[{realm}] cakupan peran token worker IdP hanya manage-users", str(peta))

    # Atribut rs_intent_id: dideklarasikan, hanya Admin (lihat/ubah), tanpa mapper token.
    profil = ADMIN.get(f"{realm}/users/profile")
    atr = next((a for a in profil.get("attributes", []) if a.get("name") == "rs_intent_id"), None)
    periksa(atr is not None and (atr.get("permissions") or {}).get("view") == ["admin"]
            and (atr.get("permissions") or {}).get("edit") == ["admin"] and not atr.get("multivalued"),
            f"[{realm}] user profile: rs_intent_id hanya Admin (view/edit admin), tunggal", str(atr))
    mapper = [m for kl in ADMIN.get(f"{realm}/clients") for m in (kl.get("protocolMappers") or [])
              if (m.get("config") or {}).get("user.attribute") == "rs_intent_id"]
    mapper += [m for sc in ADMIN.get(f"{realm}/client-scopes") for m in (sc.get("protocolMappers") or [])
               if (m.get("config") or {}).get("user.attribute") == "rs_intent_id"]
    periksa(mapper == [], f"[{realm}] tidak ada protocol mapper untuk rs_intent_id", str([m.get("name") for m in mapper]))

    r = k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/token",
                  form={"grant_type": "client_credentials", "client_id": PEKERJA_IDP, "client_secret": rahasia or ""})
    if not periksa(r.status == 200, f"[{realm}] token client credentials worker IdP terbit", f"HTTP {r.status}"):
        return
    tok_worker = r.json()["access_token"]
    periksa("rs_intent_id" not in klaim(tok_worker), f"[{realm}] token worker tanpa klaim rs_intent_id")
    h = {"Authorization": "Bearer " + tok_worker}

    def panggil(metode, path, body=None):
        return k.request(metode, f"{BASE}/admin/realms/{path}", headers=h, data=body)

    asli = smtp_ke_penangkap(realm)
    uid = None
    try:
        niat = str(uuid.uuid4())
        surel = f"a30-{secrets.token_hex(4)}@uji.invalid"
        r = panggil("POST", f"{realm}/users", {"username": surel, "email": surel, "enabled": True, "emailVerified": False,
                                               "attributes": {"rs_intent_id": [niat]}})
        lokasi = r.location or ""
        periksa(r.status == 201 and "/users/" in lokasi, f"[{realm}] worker membuat pengguna beratribut rs_intent_id (201 + Location)", f"HTTP {r.status}")
        if r.status != 201:
            return
        uid = lokasi.rsplit("/", 1)[1]
        USER_UJI.append((realm, uid))
        r = panggil("POST", f"{realm}/users", {"username": f"x{surel}", "email": f"x{surel}", "enabled": True,
                                               "attributes": {"rs_intent_id": ["bukan-uuid"]}})
        periksa(r.status == 400, f"[{realm}] rs_intent_id bukan UUID ditolak validasi user profile (400)", f"HTTP {r.status}")
        r = panggil("POST", f"{realm}/users", {"username": surel, "email": surel, "enabled": True,
                                               "attributes": {"rs_intent_id": [str(uuid.uuid4())]}})
        periksa(r.status == 409, f"[{realm}] email sama ditolak 409 (worker lalu mencari menurut atribut)", f"HTTP {r.status}")
        r = panggil("GET", f"{realm}/users?q=rs_intent_id:{niat}&briefRepresentation=false&first=0&max=2")
        hasil = r.json() if r.status == 200 else []
        periksa(r.status == 200 and [u.get("id") for u in hasil] == [uid]
                and (hasil[0].get("attributes") or {}).get("rs_intent_id") == [niat],
                f"[{realm}] pencarian q=rs_intent_id:<niat> mengembalikan tepat pengguna itu beserta atributnya (adopsi)",
                f"HTTP {r.status}, {len(hasil)} pengguna")
        r = panggil("GET", f"{realm}/users?q=rs_intent_id:{uuid.uuid4()}&briefRepresentation=false&first=0&max=2")
        periksa(r.status == 200 and r.json() == [], f"[{realm}] pencarian atribut niat lain kosong", f"HTTP {r.status}")
        r = panggil("GET", f"{realm}/users/{uid}/credentials")
        periksa(r.status == 200 and r.json() == [], f"[{realm}] worker membaca kredensial: pengguna baru tanpa kredensial", f"HTTP {r.status}")

        manage_realm = [x for x in ADMIN.get(f"{realm}/clients/{rm[0]['id']}/roles") if x["name"] == "manage-realm"]
        hasil = {
            "baca-klien": panggil("GET", f"{realm}/clients").status,
            "peta-manage-realm": panggil("POST", f"{realm}/users/{uid}/role-mappings/clients/{rm[0]['id']}", manage_realm).status,
            "impersonasi": panggil("POST", f"{realm}/users/{uid}/impersonation").status,
            # Realm lain = setiap realm selain realm worker sendiri (realm sendiri sah 200 untuk manage-users); TD-81.
            **{f"realm-{lain}": panggil("GET", f"{lain}/users").status for lain in ("master", "admin", "pasien", "korporat", "nakes") if lain != realm},
            "baca-event": panggil("GET", f"{realm}/events").status,
            "baca-admin-event": panggil("GET", f"{realm}/admin-events").status,
        }
        periksa(all(v == 403 for v in hasil.values()),
                f"[{realm}] worker IdP tidak dapat membaca klien, memetakan peran admin Keycloak, impersonasi, realm lain, atau event",
                str(hasil))

        sebelum = daftar_email()
        # CR-048 B48-T3: aktivasi pasien sama dengan HR (Verify Email, Update Password, rs-wa-enroll), sama dengan
        # PATIENT_ACTIVATION_ACTIONS backend. Realm admin: ADMIN_ACTIVATION_ACTIONS (TOTP, US-208 TD-102).
        aksi = AKSI_AKTIVASI_ADMIN if realm == "admin" else AKSI_AKTIVASI_HR
        r = panggil("PUT", f"{realm}/users/{uid}/execute-actions-email?lifespan=86400", aksi)
        periksa(r.status == 204, f"[{realm}] worker: execute-actions-email lifespan 86400 {aksi} diterima (204)", f"HTTP {r.status}")
        nama, raw = baca_email(sebelum)
        periksa(raw is not None and tautan_atur_ulang(raw) is not None, f"[{realm}] email aktivasi terkirim dengan tautan token aksi")

        # Atribut tidak masuk token pengguna: pengguna yang sama diaktifkan oleh admin uji lalu masuk.
        rep = ADMIN.get(f"{realm}/users/{uid}")
        rep["emailVerified"] = True
        rep["requiredActions"] = []
        ADMIN.call("PUT", f"{realm}/users/{uid}", rep)
        user = UserUji.__new__(UserUji)
        user.realm, user.email, user.otp_key, user.recovery, user._dipakai = realm, surel, None, [], set()
        user.id = uid
        user.password = "Uji-" + secrets.token_urlsafe(12)
        ADMIN.call("PUT", f"{realm}/users/{uid}/reset-password", {"type": "password", "value": user.password, "temporary": False})
        periksa((ADMIN.get(f"{realm}/users/{uid}").get("attributes") or {}).get("rs_intent_id") == [niat],
                f"[{realm}] atribut rs_intent_id tetap setelah perubahan oleh admin")
        if realm in REALM_WA and not WA_AKTIF:
            print(f"  INFO [{realm}] login HR (kode WhatsApp) butuh otp-relay: klaim rs_intent_id di token tidak diperiksa")
            tok = None
        else:
            tok = login_mfa_lengkap(realm, user)
        if tok is not None:
            semua = {}
            semua.update(klaim(tok["access_token"]))
            if tok.get("id_token"):
                semua.update(klaim(tok["id_token"]))
            ui = k.request("GET", f"{BASE}/realms/{realm}/protocol/openid-connect/userinfo",
                           headers={"Authorization": "Bearer " + tok["access_token"]})
            if ui.status == 200:
                semua.update(ui.json() or {})
            periksa("rs_intent_id" not in semua and niat not in json.dumps(semua),
                    f"[{realm}] rs_intent_id tidak ada di token akses, ID token, maupun userinfo", str(sorted(semua)))
        r = panggil("GET", f"{realm}/users/{uid}/credentials")
        jenis = sorted(x.get("type") for x in (r.json() if r.status == 200 else []))
        periksa(r.status == 200 and "password" in jenis,
                f"[{realm}] worker melihat pengguna berkredensial (prasyarat penolakan email aktivasi/hapus yatim)", str(jenis))

        # TD-1920: job Rust sesi aktif terhadap Keycloak ini (realm pasien), sebelum sesi token diakhiri di bawah.
        if realm == "pasien" and tok is not None:
            cek_job_sesi_rust(realm, uid, user, klaim(tok["access_token"]).get("sid"))

        # US-110: sesi aktif aplikasi pasien dan Back Office (realm admin, TD-1964).
        if realm in ("pasien", "admin") and tok is not None:
            cek_sesi_aktif_pekerja(realm, panggil, uid, klaim(tok["access_token"]).get("sid"))

        r = panggil("PUT", f"{realm}/users/{uid}", {"enabled": False})
        periksa(r.status == 204 and ADMIN.get(f"{realm}/users/{uid}").get("enabled") is False,
                f"[{realm}] worker menonaktifkan pengguna (204)", f"HTTP {r.status}")
        periksa((ADMIN.get(f"{realm}/users/{uid}").get("attributes") or {}).get("rs_intent_id") == [niat],
                f"[{realm}] PUT enabled=false tidak menghapus atribut rs_intent_id")
        r = panggil("POST", f"{realm}/users/{uid}/logout")
        periksa(r.status == 204, f"[{realm}] worker mengakhiri sesi pengguna (204)", f"HTTP {r.status}")
        r = panggil("DELETE", f"{realm}/users/{uid}")
        periksa(r.status == 204, f"[{realm}] worker menghapus pengguna (204)", f"HTTP {r.status}")
        r = panggil("DELETE", f"{realm}/users/{uid}")
        periksa(r.status == 404, f"[{realm}] hapus ulang 404 (worker menganggap sukses)", f"HTTP {r.status}")

        # Admin event per panggilan worker: nilai DIAMATI dan dicetak (ADR-030 butir 9, langkah 4).
        ev = ADMIN.get(f"{realm}/admin-events?first=0&max=200")
        milik = [e for e in ev if (e.get("authDetails") or {}).get("clientId") == c["id"]
                 and uid in (e.get("resourcePath") or "")]
        for e in sorted(milik, key=lambda x: x.get("time", 0)):
            jalur = (e.get("resourcePath") or "").replace(uid, "{id}")
            print(f"  INFO [{realm}] admin event worker: operationType={e.get('operationType')} "
                  f"resourceType={e.get('resourceType')} resourcePath={jalur} "
                  f"authDetails.clientId=<id internal {PEKERJA_IDP}> authDetails.userId=<service account>"
                  f"{' (sama)' if (e.get('authDetails') or {}).get('userId') == sa['id'] else ' (BEDA)'}")
        jenis_op = {(e.get("operationType"), (e.get("resourcePath") or "").replace(uid, "{id}")) for e in milik}
        periksa(("CREATE", "users/{id}") in jenis_op and ("DELETE", "users/{id}") in jenis_op
                and all((e.get("authDetails") or {}).get("userId") == sa["id"] for e in milik),
                f"[{realm}] admin event mencatat panggilan worker dengan authDetails klien worker dan service account-nya",
                str(sorted(jenis_op, key=str)))
    finally:
        pulihkan_smtp(realm, asli)


def cek_undangan_hr(realm):
    """F1-T105/F1-T107 (US-1903 AC1-AC2, US-1904 AC2; ADR-030; KEPUTUSAN-306): undangan aktivasi HR realm korporat
    seperti yang dijalankan worker IdP (apps/rs-backend modul identity, idp_worker_client.rs): pengguna tanpa
    kredensial beratribut rs_intent_id, email aksi AKSI_AKTIVASI_HR (A32-T6: VERIFY_EMAIL + UPDATE_PASSWORD +
    rs-wa-enroll, sama dengan HR_ACTIVATION_ACTIONS backend) dengan lifespan 86400. Diuji di Keycloak sungguhan: masa
    berlaku tautan 24 jam (klaim exp token aksi), aktivasi lewat tautan (email terverifikasi, password dan nomor
    WhatsApp terdaftar, tanpa sesi dan tanpa LOGIN), login pertama sesudahnya (LOGIN, amr pwd + wa_otp; A32-T6
    skenario 9), tautan yang sudah dipakai ditolak (sekali pakai), dan tautan yang kedaluwarsa ditolak tanpa mengubah
    pengguna (lifespan pendek, perilaku token aksi yang sama)."""
    if realm != "korporat":
        return
    print(f"== [{realm}] undangan aktivasi HR: kedaluwarsa dan sekali pakai (F1-T105/F1-T107)")
    klien = {c["clientId"]: c for c in ADMIN.get(f"{realm}/clients")}
    if not periksa(PEKERJA_IDP in klien, f"[{realm}] klien {PEKERJA_IDP} ada"):
        return
    rahasia = os.environ.get("RS_KC_IDP_WORKER_KORPORAT_SECRET")
    r = k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/token",
                  form={"grant_type": "client_credentials", "client_id": PEKERJA_IDP, "client_secret": rahasia or ""})
    if not periksa(r.status == 200, f"[{realm}] token worker IdP untuk undangan terbit", f"HTTP {r.status}"):
        return
    h = {"Authorization": "Bearer " + r.json()["access_token"]}

    def panggil(metode, path, body=None):
        return k.request(metode, f"{BASE}/admin/realms/{path}", headers=h, data=body)

    def buat_dan_undang(lifespan):
        """Pengguna baru seperti `idp_create_user` lalu email aksi seperti `idp_send_activation`."""
        niat = str(uuid.uuid4())
        surel = f"a105-{secrets.token_hex(4)}@uji.invalid"
        r = panggil("POST", f"{realm}/users", {"username": surel, "email": surel, "enabled": True, "emailVerified": False,
                                               "attributes": {"rs_intent_id": [niat]}})
        if not periksa(r.status == 201 and "/users/" in (r.location or ""),
                       f"[{realm}] worker membuat pengguna HR undangan (201)", f"HTTP {r.status}"):
            return None
        uid = r.location.rsplit("/", 1)[1]
        USER_UJI.append((realm, uid))
        sebelum = daftar_email()
        r = panggil("PUT", f"{realm}/users/{uid}/execute-actions-email?lifespan={lifespan}", AKSI_AKTIVASI_HR)
        if not periksa(r.status == 204, f"[{realm}] email aktivasi HR lifespan {lifespan} diterima (204)", f"HTTP {r.status}"):
            return None
        nama, raw = baca_email(sebelum)
        link = tautan_atur_ulang(raw) if raw else None
        if not periksa(link is not None, f"[{realm}] email aktivasi HR (lifespan {lifespan}) memuat tautan token aksi"):
            return None
        return uid, surel, link

    def halaman_ditolak(link):
        """Tautan tidak lagi membuka form password, TOTP, rs-wa-enroll, atau tautan token aksi lanjutan."""
        b = k.Browser(BASE)
        r = ikuti(b, b.open(link))
        p = k.Page(r.body)
        return (p.form("kc-passwd-update-form") is None and p.form("kc-totp-settings-form") is None
                and langkah_enroll(r) is None and not [hh for _, hh in p.links if "action-token" in (hh or "")])

    asli = smtp_ke_penangkap(realm)
    try:
        # 1. Tautan 24 jam: masa berlaku, aktivasi, lalu dipakai ulang ditolak.
        hasil = buat_dan_undang(86400)
        if hasil:
            uid, surel, link = hasil
            kunci = urllib.parse.parse_qs(urllib.parse.urlparse(html.unescape(link)).query).get("key", [""])[0]
            try:
                sisa = klaim(kunci).get("exp", 0) - time.time()
            except Exception:  # noqa: BLE001 (token aksi tidak terbaca = GAGAL di bawah)
                sisa = -1
            periksa(86400 - 600 <= sisa <= 86400 + 600,
                    f"[{realm}] token aksi undangan HR berlaku 24 jam (exp = sekarang + 86400 detik)", f"sisa {sisa:.0f} detik")
            user = UserUji.__new__(UserUji)
            user.realm, user.email, user.otp_key, user.recovery, user._dipakai = realm, surel, None, [], set()
            user.password = "Aktivasi-" + secrets.token_urlsafe(12)
            user.nomor = nomor_uji()
            awal_ms = int(time.time() * 1000) - 5000
            b = k.Browser(BASE)
            r = ikuti(b, b.open(link))
            for _ in range(10):
                p = k.Page(r.body)
                tautan = [hh for _, hh in p.links if "action-token" in (hh or "")]
                langkah = langkah_enroll(r)
                if langkah is not None and not WA_AKTIF:
                    break  # tanpa otp-relay pendaftaran nomor tidak dapat diselesaikan (mode ini)
                if langkah == "input":
                    r = kirim_enroll(b, r, {"send": "1", "phone": user.nomor})
                elif langkah == "code":
                    r = kirim_enroll(b, r, {"otp": OTP_KODE})
                elif langkah == "offer":
                    r = kirim_enroll(b, r, {"recovery-codes": "skip"})
                elif langkah is not None:
                    break
                elif p.form("kc-totp-settings-form"):
                    r = daftar_mfa(b, r, user)
                elif p.form("kc-recovery-codes-settings-form"):
                    r = simpan_kode_pemulihan(b, r, user)
                elif p.form("kc-passwd-update-form"):
                    f = p.form("kc-passwd-update-form")
                    time.sleep(JEDA)
                    r = ikuti(b, b.open(f["action"], dict(f["inputs"], **{"password-new": user.password, "password-confirm": user.password})))
                elif tautan:
                    r = ikuti(b, b.open(html.unescape(tautan[0])))
                else:
                    break
            info = ADMIN.get(f"{realm}/users/{uid}")
            jenis = sorted(x["type"] for x in ADMIN.get(f"{realm}/users/{uid}/credentials"))
            nomor_akun = ((info.get("attributes") or {}).get("rs_wa_phone") or [None])[0]
            ev_login = [e for e in (ADMIN.get(f"{realm}/events?user={uid}&type=LOGIN&dateFrom={awal_ms}&max=20") or [])]
            if WA_AKTIF:
                periksa(info.get("emailVerified") is True and jenis == ["password"] and nomor_akun == user.nomor
                        and not info.get("requiredActions") and r.status == 200 and kode_dari(r, realm) is None,
                        f"[{realm}] aktivasi HR lewat tautan: email terverifikasi, password dan nomor WhatsApp terdaftar, tanpa TOTP (A32-T6)",
                        f"{jenis} {info.get('requiredActions')} emailVerified={info.get('emailVerified')} nomor={'ada' if nomor_akun else 'tidak'}")
                periksa(ev_login == [] and ADMIN.get(f"{realm}/users/{uid}/sessions") == [],
                        f"[{realm}] aktivasi lewat tautan: tanpa event LOGIN dan tanpa sesi (akun aktif hanya lewat login pertama, TD-192)",
                        str(len(ev_login)))
                b2, verifier, r2 = mulai(realm)
                r2 = kirim_password(b2, r2, surel, user.password)
                r2 = kirim_f2(realm, b2, r2, OTP_KODE)
                code = kode_dari(r2, realm)
                t = tukar_kode(realm, code, verifier) if code else None
                amr = klaim(t.json()["access_token"]).get("amr") if t is not None and t.status == 200 else None
                ev_login = [e for e in (ADMIN.get(f"{realm}/events?user={uid}&type=LOGIN&dateFrom={awal_ms}&max=20") or [])]
                periksa(code is not None and amr == ["pwd", "wa_otp"] and len(ev_login) == 1,
                        f"[{realm}] login pertama sesudah aktivasi: password + kode WhatsApp, satu LOGIN, amr [pwd, wa_otp] (A32-T6 skenario 9)",
                        f"code={code is not None} amr={amr} LOGIN={len(ev_login)}")
            else:
                periksa(langkah_enroll(r) == "input" and jenis == ["password"] and nomor_akun is None and kode_dari(r, realm) is None,
                        f"[{realm}] aktivasi HR lewat tautan (tanpa otp-relay): password tersimpan, berhenti di pendaftaran nomor WhatsApp",
                        f"{langkah_enroll(r)} {jenis}")
            if WA_AKTIF:
                periksa(halaman_ditolak(link), f"[{realm}] tautan undangan HR yang sudah dipakai ditolak (sekali pakai)")
        # 2. Tautan kedaluwarsa: lifespan pendek, dibuka setelah lewat batas; pengguna tidak berubah.
        hasil = buat_dan_undang(2)
        if hasil:
            uid, surel, link = hasil
            time.sleep(5)
            periksa(halaman_ditolak(link), f"[{realm}] tautan undangan HR yang kedaluwarsa ditolak")
            info = ADMIN.get(f"{realm}/users/{uid}")
            kred = ADMIN.get(f"{realm}/users/{uid}/credentials")
            periksa(info.get("emailVerified") is False and kred == [],
                    f"[{realm}] tautan kedaluwarsa tidak memverifikasi email atau membuat kredensial",
                    f"emailVerified={info.get('emailVerified')} kredensial={len(kred)}")
    finally:
        pulihkan_smtp(realm, asli)


# ---------------------------------------------------------------------- kode WhatsApp rs-wa-otp-form (A32-T4)

OTP_KODE = os.environ.get("KC_CHECK_OTP_CODE") if WA_AKTIF else None
OTP_RELAY = env("KC_CHECK_OTP_RELAY_CONTAINER") if WA_AKTIF else None
# Kontainer PostgreSQL basis data Keycloak: sekali pakai (ephemeral) atau postgres-app compose (TD-200).
PG_KC = env("KC_CHECK_PG_CONTAINER") if WA_AKTIF else None
OTP_RAHASIA = [v for v in (os.environ.get("KC_CHECK_OTP_TOKEN"), os.environ.get("KC_CHECK_OTP_MAC_KEY")) if v]


# Nilai rs_wa_reset_pending uji: UUID huruf kecil sesuai validasi user profile realm (A32-T6); isinya tidak dibaca provider.
NIAT_PULIH = str(uuid.uuid4())


def nomor_uji():
    """Nomor sintetis acak bentuk simpan +628...; satu per user agar batas per nomor relay tidak tercapai."""
    return "+62812" + "".join(secrets.choice("0123456789") for _ in range(8))


def jumlah_tantangan_relay():
    """Jumlah permintaan tantangan yang dicatat otp-relay (event keamanan mfa_challenge, tanpa nomor)."""
    r = docker_out("logs", OTP_RELAY)
    return (r.stdout + r.stderr).count('"mfa_challenge"') or (r.stdout + r.stderr).count("mfa_challenge")


def tunggu_relay_otp(jumlah_start):
    """Tunggu sampai log otp-relay memuat `jumlah_start` baris mfa_relay_started dan kontainer berjalan."""
    for _ in range(60):
        r = docker_out("logs", OTP_RELAY)
        if (r.stdout + r.stderr).count("mfa_relay_started") >= jumlah_start and docker_out("inspect", "-f", "{{.State.Running}}", OTP_RELAY).stdout.strip() == "true":
            return True
        time.sleep(1)
    return False


def kirim_kode_wa(b, r, kode, ekstra=None):
    f = k.Page(r.body).form("kc-rs-wa-otp-form")
    if not f:
        raise RuntimeError("formulir kode WhatsApp tidak ditemukan")
    time.sleep(JEDA)
    data = dict(f["inputs"], otp=kode)
    data.update(ekstra or {})
    return f["action"], data, ikuti(b, b.open(f["action"], data))


# Langkah subalur formulir alur uji A32-T4. KEPUTUSAN-796: rs-wa-gate adalah formulir password itu sendiri (bawaan
# auth-username-password-form dibungkus, gerbang diperiksa sesudah password valid), selalu sebelum rs-wa-otp-form.
ALUR_WA = ("rs-wa-gate", "rs-wa-otp-form")
# K1: alur uji tanpa gerbang (salah susun) untuk membuktikan pertahanan subject() rs-wa-otp-form sendiri.
ALUR_TANPA_GERBANG = ("auth-username-password-form", "rs-wa-otp-form")


def buat_alur_uji(realm, alias, langkah):
    """Alur uji top-level seperti alur browser: auth-cookie ALTERNATIVE (SSO dan autentikasi ulang prompt=login) lalu
    subalur formulir ALTERNATIVE berisi `langkah` REQUIRED berurutan. Mengembalikan (id alur, {providerId: id
    eksekusi}) atau None bila gagal (sudah dicatat GAGAL)."""
    r = ADMIN.call("POST", f"{realm}/authentication/flows",
                   {"alias": alias, "providerId": "basic-flow", "topLevel": True, "builtIn": False, "description": "uji A32-T4"})
    if not periksa(r.status == 201, f"[{realm}] alur uji {alias[:6]}... dibuat", f"HTTP {r.status} {r.body[:200]}"):
        return None
    r = ADMIN.call("POST", f"{realm}/authentication/flows/{alias}/executions/execution", {"provider": "auth-cookie"})
    if not periksa(r.status == 201, f"[{realm}] eksekusi auth-cookie di alur uji", f"HTTP {r.status}"):
        return None
    sub = alias + "-formulir"
    r = ADMIN.call("POST", f"{realm}/authentication/flows/{alias}/executions/flow",
                   {"alias": sub, "type": "basic-flow", "provider": "registration-page-form", "description": "uji A32-T4"})
    if not periksa(r.status == 201, f"[{realm}] subalur formulir di alur uji", f"HTTP {r.status} {r.body[:200]}"):
        return None
    for prov in langkah:
        r = ADMIN.call("POST", f"{realm}/authentication/flows/{sub}/executions/execution", {"provider": prov})
        if not periksa(r.status == 201, f"[{realm}] eksekusi {prov} terdaftar di alur uji (provider termuat)", f"HTTP {r.status} {r.body[:200]}"):
            return None
    for e in flow_exec(realm, alias):
        ADMIN.call("PUT", f"{realm}/authentication/flows/{alias}/executions",
                   dict(e, requirement="REQUIRED" if e.get("level", 0) > 0 else "ALTERNATIVE"))
    exe = flow_exec(realm, alias)
    dalam = [e for e in exe if e.get("level", 0) > 0]
    periksa([e["providerId"] for e in dalam] == list(langkah) and all(e["requirement"] == "REQUIRED" for e in dalam)
            and [e.get("providerId") for e in exe if e.get("level", 0) == 0][:1] == ["auth-cookie"],
            f"[{realm}] alur uji: auth-cookie, lalu {', '.join(langkah)} REQUIRED berurutan",
            str([(e.get('providerId') or e.get('displayName'), e['requirement']) for e in exe]))
    flow_id = next(f["id"] for f in ADMIN.get(f"{realm}/authentication/flows") if f["alias"] == alias)
    return flow_id, {e["providerId"]: e["id"] for e in dalam}


def normalisasi_nilai(body):
    """Seperti normalisasi(), tetapi nilai isian (`value=`, `checked`) TIDAK dibuang (F1 review keamanan 96090bc):
    perbandingan gerbang dengan password salah memakai pengguna dan ketikan yang sama, jadi nilai isian wajib identik.
    Yang dibuang hanya URL bersesi (session_code, tab_id, execution, client_data) dan isi skrip, yang berbeda per
    respons di kedua jalur; parameter execution diperiksa terpisah."""
    b = re.sub(r"<script\b.*?</script>", "<script/>", body, flags=re.S | re.I)
    b = re.sub(r'\b(action|href)="[^"]*(?:session_code|tab_id|execution|client_data)[^"]*"', r'\1="#"', b)
    b = re.sub(r"\s+", " ", b)
    return re.sub(r">\s*<", ">\n<", b).strip()


def bandingkan_dengan_nilai(realm, nama, salah, gerbang):
    a, g = normalisasi_nilai(salah.body), normalisasi_nilai(gerbang.body)
    rincian = ""
    if a != g:
        rincian = "\n".join(list(difflib.unified_diff(a.splitlines(), g.splitlines(), "password salah", "gerbang", lineterm="", n=1))[:30])
    return periksa(salah.status == gerbang.status and a == g,
                   f"[{realm}] gerbang '{nama}': status dan DOM termasuk nilai isian identik dengan password salah (F1)", rincian)


def eksekusi_dari(r, form_id):
    f = k.Page(r.body).form(form_id)
    if not f:
        return None
    return urllib.parse.parse_qs(urllib.parse.urlsplit(f["action"]).query).get("execution", [None])[0]


def cek_wa_otp(realm):
    """A32-T4 (ADR-032 butir 3 dan 4, KEPUTUSAN-757, 760, 761, 762) atas Keycloak dan otp-relay nyata, sejak A32-T6
    lewat alur browser realm sungguhan (rs-browser-mfa) dan atribut resmi user profile. Klien uji publik tanpa override
    alur (kode otorisasi ke redirect uji). Hanya butir 8 (K1, alur salah susun tanpa gerbang) yang memakai alur uji
    sementara dengan override; semuanya dihapus di akhir."""
    print(f"== [{realm}] kode WhatsApp rs-wa-otp-form dan gerbang rs-wa-gate di alur realm (A32-T4, A32-T6)")
    tag = secrets.token_hex(3)
    alias = f"t31-wa-{tag}"
    alias_k1 = f"t31-wa-k1-{tag}"
    redirect = "http://127.0.0.1/uji-wa-callback"
    klien_id = None
    klien_k1 = None
    try:
        id_eks = {e["providerId"]: e["id"] for e in flow_exec(realm, "rs-browser-mfa") if e.get("providerId")}
        prov = {p["id"]: p for p in ADMIN.get(f"{realm}/authentication/authenticator-providers")}
        periksa("rs-wa-otp-form" in prov and "rs-wa-gate" in prov and set(ALUR_WA) <= set(id_eks),
                f"[{realm}] kedua autentikator terdaftar dan dipakai alur browser realm")
        r = ADMIN.call("POST", f"{realm}/clients", {
            "clientId": alias, "publicClient": True, "standardFlowEnabled": True, "directAccessGrantsEnabled": False,
            "redirectUris": [redirect], "attributes": {"pkce.code.challenge.method": "S256"}})
        if not periksa(r.status == 201, f"[{realm}] klien uji tanpa override alur dibuat (alur browser realm)", f"HTTP {r.status}"):
            return
        klien_id = r.location.rsplit("/", 1)[1]
        kl = {"client_id": alias, "redirect": redirect, "secret": None}

        def kode_klien(r):
            if r.status in (302, 303) and (r.location or "").startswith(redirect):
                return urllib.parse.parse_qs(urllib.parse.urlsplit(r.location).query).get("code", [None])[0]
            return None

        def user(nama, **attr):
            u = UserUji(realm, nama)
            rep = ADMIN.get(f"{realm}/users/{u.id}")
            rep["attributes"] = {a: [v] for a, v in attr.items() if v is not None}
            r = ADMIN.call("PUT", f"{realm}/users/{u.id}", rep)
            if r.status != 204:
                raise RuntimeError(f"atribut user uji tidak tersimpan: HTTP {r.status}")
            simpan = ADMIN.get(f"{realm}/users/{u.id}").get("attributes") or {}
            if any(simpan.get(a) != [v] for a, v in attr.items() if v is not None):
                raise RuntimeError("atribut user uji tidak terbaca kembali")
            return u

        def sampai_kode(u):
            b, verifier, r = mulai(realm, klien=kl)
            r = kirim_password(b, r, u.email, u.password)
            return b, verifier, r

        # 1. Jalur benar: kode dari relay, petunjuk 4 digit, kode otorisasi, token.
        nomor = nomor_uji()
        u = user("wa-ok", rs_wa_phone=nomor)
        sebelum = jumlah_tantangan_relay()
        b, verifier, r = sampai_kode(u)
        halaman_kode = r.body
        periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and kode_klien(r) is None,
                f"[{realm}] password benar berhenti di halaman kode WhatsApp, tanpa kode otorisasi")
        periksa(nomor[-4:] in r.body and nomor not in r.body and nomor[3:] not in r.body,
                f"[{realm}] halaman kode hanya menampilkan 4 digit terakhir nomor")
        periksa(jumlah_tantangan_relay() == sebelum + 1, f"[{realm}] tepat satu tantangan diminta ke otp-relay saat halaman kode dibuka")
        periksa("Kode berlaku 5 menit." in k.unescape(r.body), f"[{realm}] umur kode di layar dari expires_in_s relay (300 detik = 5 menit, K3)")
        _, _, r2 = kirim_kode_wa(b, r, "", {"resend": "1"})
        periksa(jumlah_tantangan_relay() == sebelum + 1 and "detik" in r2.body and k.Page(r2.body).form("kc-rs-wa-otp-form") is not None,
                f"[{realm}] kirim ulang dalam 60 detik ditolak sebelum relay dipanggil (KEPUTUSAN-760)")
        aksi, data, r = kirim_kode_wa(b, r2, OTP_KODE.lower())
        code = kode_klien(r)
        periksa(code is not None, f"[{realm}] kode benar (huruf kecil dinormalisasi) menerbitkan kode otorisasi", f"HTTP {r.status}")
        if code:
            t = tukar_kode(realm, code, verifier, klien=kl)
            periksa(t.status == 200, f"[{realm}] kode otorisasi ditukar dengan token", f"HTTP {t.status}")
        # 2. Replay: kiriman kode yang sama diulang sesudah berhasil tidak menerbitkan kode baru.
        time.sleep(JEDA)
        r = ikuti(b, b.open(aksi, data))
        periksa(kode_klien(r) is None, f"[{realm}] kiriman kode yang sudah dipakai diulang tidak menerbitkan kode otorisasi (replay)", f"HTTP {r.status}")

        # 3. Kode salah lalu benar: dihitung brute force kategori otp, login berhasil mereset hitungan.
        u = user("wa-salah", rs_wa_phone=nomor_uji())
        b, verifier, r = sampai_kode(u)
        _, _, r = kirim_kode_wa(b, r, "ZZZZZZ" if OTP_KODE != "ZZZZZZ" else "YYYYYY")
        periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and kode_klien(r) is None
                and "Kode tidak sesuai atau sudah tidak berlaku" in k.unescape(r.body),
                f"[{realm}] kode salah ditolak dengan pesan kode, tetap di halaman kode")
        time.sleep(1)
        periksa(percobaan_gagal(realm, u.id).get("numFailures") == 1, f"[{realm}] kode salah dihitung brute force (failureChallenge, kategori otp)")
        ev = ADMIN.get(f"{realm}/events?type=LOGIN_ERROR&user={u.id}&max=10") or []
        periksa(any(e.get("error") == "invalid_user_credentials" and (e.get("details") or {}).get("rs_wa_reason") == "wrong" for e in ev),
                f"[{realm}] event LOGIN_ERROR invalid_user_credentials dengan alasan wrong", str([(e.get('error'), e.get('details')) for e in ev][:3]))
        _, _, r = kirim_kode_wa(b, r, OTP_KODE)
        periksa(kode_klien(r) is not None, f"[{realm}] kode benar sesudah satu kode salah masih diterima")
        time.sleep(1)
        periksa(percobaan_gagal(realm, u.id).get("numFailures") == 0, f"[{realm}] login berhasil mereset hitungan gagal")

        # 4. Lima kode salah: akun terkunci sementara (maxTemporaryLockouts 0, permanentLockout false), kode benar ditolak.
        u = user("wa-kunci", rs_wa_phone=nomor_uji())
        b, verifier, r = sampai_kode(u)
        for _ in range(5):
            _, _, r = kirim_kode_wa(b, r, "ZZZZZZ" if OTP_KODE != "ZZZZZZ" else "YYYYYY")
        time.sleep(1)
        bf = percobaan_gagal(realm, u.id)
        periksa(bf.get("disabled") is True and bf.get("numFailures") == 5, f"[{realm}] 5 kode WhatsApp salah mengunci akun (brute force Keycloak)", str(bf))
        periksa(ADMIN.get(f"{realm}/users/{u.id}").get("enabled") is True, f"[{realm}] kunci sementara, bukan nonaktif permanen (maxTemporaryLockouts 0)")
        if k.Page(r.body).form("kc-rs-wa-otp-form"):
            _, _, r = kirim_kode_wa(b, r, OTP_KODE)
        periksa(kode_klien(r) is None, f"[{realm}] saat terkunci kode benar tidak menerbitkan kode otorisasi")
        b, verifier, r = sampai_kode(u)
        periksa(kode_klien(r) is None and k.Page(r.body).form("kc-rs-wa-otp-form") is None and pesan_galat(r) == PESAN_SERAGAM,
                f"[{realm}] akun terkunci: password benar tidak menuju halaman kode, pesan seragam", repr(pesan_galat(r)))

        # 5. Gerbang (KEPUTUSAN-762): tanpa nomor terverifikasi, hanya nomor pending, atau pemulihan menunggu.
        acuan = UserUji(realm, "wa-acuan")
        b, _, r = mulai(realm, klien=kl)
        r = kirim_password(b, r, acuan.email, "Salah-" + secrets.token_hex(6))
        halaman = {"password salah": r}
        eks_password = eksekusi_dari(r, "kc-form-login")
        periksa(eks_password == id_eks[ALUR_WA[0]], f"[{realm}] acuan: formulir password salah menunjuk eksekusi password")
        kasus = {
            "tanpa nomor": {},
            "hanya nomor pending": {"rs_wa_phone_pending": nomor_uji()},
            "pemulihan menunggu": {"rs_wa_phone": nomor_uji(), "rs_wa_reset_pending": NIAT_PULIH},
        }
        alasan = {"tanpa nomor": "not_enrolled", "hanya nomor pending": "not_enrolled", "pemulihan menunggu": "reset_pending"}
        for nama, attr in kasus.items():
            g = user("wa-gerbang", **attr)
            sebelum = jumlah_tantangan_relay()
            b, _, r = mulai(realm, klien=kl)
            r = kirim_password(b, r, g.email, g.password)
            halaman[nama] = r
            periksa(r.status == halaman["password salah"].status and kode_klien(r) is None and pesan_galat(r) == PESAN_SERAGAM,
                    f"[{realm}] gerbang '{nama}': status dan pesan sama dengan password salah", f"HTTP {r.status} {pesan_galat(r)!r}")
            periksa(eksekusi_dari(r, "kc-form-login") == eks_password,
                    f"[{realm}] gerbang '{nama}': parameter execution = id eksekusi password, yang kini juga gerbang (762 a, KEPUTUSAN-796)")
            periksa(r.status != 400 and "kc-rs-wa-otp-form" not in r.body, f"[{realm}] gerbang '{nama}': bukan halaman 400 dan bukan halaman kode (762 e)")
            time.sleep(1)
            periksa(percobaan_gagal(realm, g.id).get("numFailures") == 1, f"[{realm}] gerbang '{nama}': dihitung brute force seperti password salah (762 b)")
            periksa(jumlah_tantangan_relay() == sebelum, f"[{realm}] gerbang '{nama}': otp-relay tidak dipanggil")
            ev = ADMIN.get(f"{realm}/events?type=LOGIN_ERROR&user={g.id}&max=10") or []
            periksa(any((e.get("details") or {}).get("rs_wa_gate") == alasan[nama] and e.get("error") == "invalid_user_credentials" for e in ev)
                    and not any("+62" in json.dumps(e) for e in ev),
                    f"[{realm}] gerbang '{nama}': alasan hanya di event, tanpa nomor (762 d)", str([e.get('details') for e in ev][:2]))
            # (c) login biasa: sesi tidak menyimpan pengguna atau progres (N2 review ulang 2aa8d96).
            # (i) POST tanpa password tidak maju: tetap formulir password, tanpa halaman kode dan kode otorisasi.
            f = k.Page(r.body).form("kc-form-login")
            time.sleep(JEDA)
            r = ikuti(b, b.open(f["action"], {"username": g.email, "password": "", "credentialId": ""}))
            periksa(k.Page(r.body).form("kc-form-login") is not None and k.Page(r.body).form("kc-rs-wa-otp-form") is None
                    and kode_klien(r) is None and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] gerbang '{nama}': sesudah ditolak, POST tanpa password tidak maju (762 c)")
            # (ii) POST langsung ke action eksekusi rs-wa-otp-form: tanpa halaman kode, tanpa kode otorisasi, relay diam.
            f = k.Page(r.body).form("kc-form-login")
            u_aksi = urllib.parse.urlsplit(k.unescape(f["action"]))
            q = urllib.parse.parse_qs(u_aksi.query)
            q["execution"] = [id_eks["rs-wa-otp-form"]]
            aksi_otp = urllib.parse.urlunsplit(u_aksi._replace(query=urllib.parse.urlencode(q, doseq=True)))
            time.sleep(JEDA)
            r = ikuti(b, b.open(aksi_otp, {"otp": OTP_KODE}))
            periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is None and kode_klien(r) is None and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] gerbang '{nama}': sesudah ditolak, POST langsung ke eksekusi rs-wa-otp-form tanpa halaman kode dan kode otorisasi (762 c)",
                    f"HTTP {r.status}")
            # Password salah berikutnya di sesi yang sama: formulir password biasa dengan pesan seragam.
            b, _, r = mulai(realm, browser=b, klien=kl)
            r = ikuti(b, r)
            r = kirim_password(b, r, g.email, "Salah-" + secrets.token_hex(6))
            periksa(k.Page(r.body).form("kc-form-login") is not None and pesan_galat(r) == PESAN_SERAGAM,
                    f"[{realm}] gerbang '{nama}': sesudah ditolak, password salah berikutnya tetap di formulir password (762 c)")
        cek_dom_seragam(realm, halaman)

        # 5b. F1 (review keamanan 96090bc): gerbang identik dengan password salah juga bila formulir diisi Keycloak dari
        # login_hint atau cookie KEYCLOAK_REMEMBER_ME, dengan rememberMe=on, dan pada autentikasi ulang prompt=login.
        # Pengguna dan ketikan sama di kedua jalur, jadi DOM dibandingkan TANPA membuang nilai isian.
        def pasangan(nama, siapkan=None, ekstra_auth=None, ekstra_form=None):
            g = user("wa-f1", **({"rs_wa_phone": nomor_uji(), "rs_wa_reset_pending": NIAT_PULIH} if nama.endswith("pemulihan") else {}))
            hasil = {}
            sebelum = jumlah_tantangan_relay()
            for jalur, sandi in (("salah", "Salah-" + secrets.token_hex(6)), ("gerbang", g.password)):
                b = k.Browser(BASE)
                if siapkan:
                    siapkan(b)
                b, _, r = mulai(realm, browser=b, klien=kl, ekstra=ekstra_auth)
                f = k.Page(r.body).form("kc-form-login")
                if not f:
                    raise RuntimeError("formulir login tidak ditemukan")
                time.sleep(JEDA)
                data = {"username": g.email, "password": sandi, "credentialId": ""}
                data.update(ekstra_form or {})
                hasil[jalur] = ikuti(b, b.open(f["action"], data))
            w, gt = hasil["salah"], hasil["gerbang"]
            periksa(kode_klien(gt) is None and pesan_galat(gt) == PESAN_SERAGAM and k.Page(gt.body).form("kc-rs-wa-otp-form") is None
                    and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] gerbang '{nama}': ditolak dengan pesan seragam, tanpa halaman kode dan tanpa panggilan relay")
            periksa(eksekusi_dari(gt, "kc-form-login") == eksekusi_dari(w, "kc-form-login") == eks_password,
                    f"[{realm}] gerbang '{nama}': parameter execution sama dengan password salah")
            bandingkan_dengan_nilai(realm, nama, w, gt)
            time.sleep(1)
            periksa(percobaan_gagal(realm, g.id).get("numFailures") == 2, f"[{realm}] gerbang '{nama}': dihitung brute force sekali per percobaan")
            # N1 review ulang 2aa8d96: detail event gerbang = detail event password salah ditambah rs_wa_gate saja.
            ev = [e for e in (ADMIN.get(f"{realm}/events?type=LOGIN_ERROR&user={g.id}&max=10") or [])
                  if e.get("error") == "invalid_user_credentials"]
            ev_g = [set((e.get("details") or {})) for e in ev if "rs_wa_gate" in (e.get("details") or {})]
            ev_w = [set((e.get("details") or {})) for e in ev if "rs_wa_gate" not in (e.get("details") or {})]
            periksa(len(ev_g) == 1 and len(ev_w) == 1 and ev_g[0] - {"rs_wa_gate"} == ev_w[0] and "remember_me" not in ev_g[0],
                    f"[{realm}] gerbang '{nama}': detail event sama dengan password salah selain rs_wa_gate (N1)",
                    f"gerbang={sorted(ev_g[0]) if ev_g else None} salah={sorted(ev_w[0]) if ev_w else None}")

        hint = "zzz-" + secrets.token_hex(3) + "@uji.invalid"
        pasangan("login_hint", ekstra_auth={"login_hint": hint})
        pasangan("login_hint, pemulihan", ekstra_auth={"login_hint": hint})

        def cookie_ingat(b):
            b.cookies[(f"/realms/{realm}/", "KEYCLOAK_REMEMBER_ME")] = "username:" + urllib.parse.quote(hint)
        pasangan("cookie KEYCLOAK_REMEMBER_ME", siapkan=cookie_ingat)
        pasangan("rememberMe=on", ekstra_form={"rememberMe": "on"})
        pasangan("cookie KEYCLOAK_REMEMBER_ME dan rememberMe=on", siapkan=cookie_ingat, ekstra_form={"rememberMe": "on"})

        # Autentikasi ulang prompt=login: HR sudah masuk penuh (sesi SSO), lalu pemulihan menunggu diset. Formulir ulang
        # (nama pengguna tersembunyi): password salah lalu password benar di sesi yang sama.
        u = user("wa-f1-ulang", rs_wa_phone=nomor_uji())
        b, verifier, r = sampai_kode(u)
        _, _, r = kirim_kode_wa(b, r, OTP_KODE)
        if periksa(kode_klien(r) is not None, f"[{realm}] gerbang 'prompt=login': login penuh pertama berhasil (sesi SSO)"):
            rep = ADMIN.get(f"{realm}/users/{u.id}")
            rep["attributes"] = dict(rep.get("attributes") or {}, rs_wa_reset_pending=[NIAT_PULIH])
            ADMIN.call("PUT", f"{realm}/users/{u.id}", rep)
            sebelum = jumlah_tantangan_relay()
            b, _, r = mulai(realm, browser=b, klien=kl, ekstra={"prompt": "login"})
            r = ikuti(b, r)
            f = k.Page(r.body).form("kc-form-login")
            if periksa(f is not None and "username" not in f["inputs"], f"[{realm}] gerbang 'prompt=login': formulir autentikasi ulang tanpa isian email"):
                w = kirim_password_ulang(b, r, "Salah-" + secrets.token_hex(6))
                gt = kirim_password_ulang(b, w, u.password)
                periksa(kode_klien(gt) is None and pesan_galat(gt) == PESAN_SERAGAM and jumlah_tantangan_relay() == sebelum,
                        f"[{realm}] gerbang 'prompt=login': password benar ditolak dengan pesan seragam, tanpa panggilan relay")
                periksa(eksekusi_dari(gt, "kc-form-login") == eksekusi_dari(w, "kc-form-login"),
                        f"[{realm}] gerbang 'prompt=login': parameter execution sama dengan password salah")
                bandingkan_dengan_nilai(realm, "prompt=login", w, gt)

        # 6. Catatan sesi tidak dipersistenkan; log dan basis data tanpa kode, MAC, token, atau nomor uji.
        u = user("wa-jejak", rs_wa_phone=nomor_uji())
        nomor_jejak = ADMIN.get(f"{realm}/users/{u.id}")["attributes"]["rs_wa_phone"][0]
        b, verifier, r = sampai_kode(u)
        dump = subprocess.run(["docker", "exec", PG_KC, "pg_dump", "-h", "127.0.0.1", "-U", "keycloak", "-d", "keycloak", "--data-only"],
                              capture_output=True, text=True)
        periksa(dump.returncode == 0 and "rs-wa-otp.challenge" not in dump.stdout and "rs-wa-otp.last-sent" not in dump.stdout,
                f"[{realm}] catatan tantangan (MAC, salt) tidak ada di basis data Keycloak saat halaman kode terbuka", f"rc={dump.returncode}")
        log_kc = docker_out("logs", KC_CONTAINER)
        log_relay = docker_out("logs", OTP_RELAY)
        semua_log = log_kc.stdout + log_kc.stderr + log_relay.stdout + log_relay.stderr
        bocor = [n for n, v in (("kode", OTP_KODE), ("nomor", nomor_jejak), ("nomor tanpa +", nomor_jejak[1:]), ("nomor pertama", nomor))
                 if v in semua_log] + [f"rahasia{i}" for i, v in enumerate(OTP_RAHASIA) if v in semua_log]
        periksa(bocor == [], f"[{realm}] log Keycloak dan otp-relay tanpa kode, nomor, token pembawa, atau K_host", str(bocor))
        periksa("rs-wa-otp-form: siap" in log_kc.stdout + log_kc.stderr,
                f"[{realm}] provider membaca opsi SPI dari variabel lingkungan KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__* (KEPUTUSAN-793)")
        ev = ADMIN.get(f"{realm}/events?user={u.id}&max=50") or []
        periksa(not any(OTP_KODE in json.dumps(e) or "+62" in json.dumps(e) for e in ev), f"[{realm}] event tanpa kode dan nomor")

        # 7. Relay mati: halaman kode menampilkan "belum terkirim", tidak ada jalan pintas; relay hidup lagi sesudahnya.
        u = user("wa-relaymati", rs_wa_phone=nomor_uji())
        r_log = docker_out("logs", OTP_RELAY)
        start_awal = (r_log.stdout + r_log.stderr).count("mfa_relay_started")
        docker_out("stop", "-t", "2", OTP_RELAY)
        try:
            b, verifier, r = sampai_kode(u)
            periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and "Kode belum dapat dikirim" in k.unescape(r.body)
                    and kode_klien(r) is None, f"[{realm}] relay mati: halaman kode dengan pesan belum terkirim, tanpa kode otorisasi")
            _, _, r = kirim_kode_wa(b, r, OTP_KODE)
            periksa(kode_klien(r) is None, f"[{realm}] relay mati: kode tetap demo pun ditolak (gagal-tertutup, tanpa tantangan aktif)")
        finally:
            docker_out("start", OTP_RELAY)
            periksa(tunggu_relay_otp(start_awal + 1), f"[{realm}] otp-relay hidup lagi sesudah uji relay mati")

        # 8. K1 (review kode 96090bc): alur salah susun tanpa gerbang. Pemulihan menunggu tetap menutup rs-wa-otp-form
        # sendiri (subject() tanpa penerima): tidak ada kode diminta ke relay, kode tetap demo ditolak.
        hasil = buat_alur_uji(realm, alias_k1, ALUR_TANPA_GERBANG)
        if hasil:
            r = ADMIN.call("POST", f"{realm}/clients", {
                "clientId": alias_k1, "publicClient": True, "standardFlowEnabled": True, "directAccessGrantsEnabled": False,
                "redirectUris": [redirect], "attributes": {"pkce.code.challenge.method": "S256"},
                "authenticationFlowBindingOverrides": {"browser": hasil[0]}})
            if periksa(r.status == 201, f"[{realm}] klien uji alur tanpa gerbang dibuat", f"HTTP {r.status}"):
                klien_k1 = r.location.rsplit("/", 1)[1]
                kl1 = {"client_id": alias_k1, "redirect": redirect, "secret": None}
                u = user("wa-k1", rs_wa_phone=nomor_uji(), rs_wa_reset_pending=NIAT_PULIH)
                sebelum = jumlah_tantangan_relay()
                b, _, r = mulai(realm, klien=kl1)
                r = kirim_password(b, r, u.email, u.password)
                periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and "Kode belum dapat dikirim" in k.unescape(r.body)
                        and kode_klien(r) is None and jumlah_tantangan_relay() == sebelum,
                        f"[{realm}] tanpa gerbang, pemulihan menunggu: rs-wa-otp-form tidak meminta kode ke relay (subject tanpa penerima)")
                if k.Page(r.body).form("kc-rs-wa-otp-form"):
                    _, _, r = kirim_kode_wa(b, r, OTP_KODE)
                periksa(kode_klien(r) is None and jumlah_tantangan_relay() == sebelum,
                        f"[{realm}] tanpa gerbang, pemulihan menunggu: kode tetap demo ditolak, tanpa kode otorisasi")

        # 9. Passkeys aktif di realm: password salah merender data WebAuthn yang tidak dapat ditiru gerbang, jadi
        # rs-wa-gate gagal-tertutup (tidak ada formulir, tidak ada kode otorisasi). Fitur PASSKEYS bertipe DEFAULT di 26.8.2.
        # Nilai bawaan null tidak muncul di representasi (Jackson NON_NULL); null dan false sama-sama mati.
        rep_realm = ADMIN.get(realm)
        asli_pk = rep_realm.get("webAuthnPolicyPasswordlessPasskeysEnabled")
        # Keycloak 26.8.2 hanya menerapkan kebijakan passwordless bila RpEntityName ikut dikirim
        # (DefaultExportImportManager.updateRealm), jadi seluruh bidang kebijakan itu dikirim ulang.
        kebijakan = {k_: v for k_, v in rep_realm.items() if k_.startswith("webAuthnPolicyPasswordless")}

        def passkeys(nilai):
            return ADMIN.call("PUT", realm, dict(kebijakan, realm=realm, webAuthnPolicyPasswordlessPasskeysEnabled=nilai))
        periksa(asli_pk in (None, False), f"[{realm}] passkeys mati di realm (prasyarat rs-wa-gate, KEPUTUSAN-796)", str(asli_pk))
        try:
            passkeys(True)
            if periksa(ADMIN.get(realm).get("webAuthnPolicyPasswordlessPasskeysEnabled") is True, f"[{realm}] uji: passkeys diaktifkan sementara"):
                b, _, r = mulai(realm, klien=kl)
                periksa(k.Page(r.body).form("kc-form-login") is None and kode_klien(r) is None,
                        f"[{realm}] passkeys aktif: rs-wa-gate gagal-tertutup (tanpa formulir dan kode otorisasi)", f"HTTP {r.status}")
        finally:
            passkeys(bool(asli_pk))
        periksa(ADMIN.get(realm).get("webAuthnPolicyPasswordlessPasskeysEnabled") in (None, False), f"[{realm}] pengaturan passkeys dipulihkan")

    finally:
        for kid in (klien_id, klien_k1):
            if kid:
                ADMIN.call("DELETE", f"{realm}/clients/{kid}")
        flows = [f for f in ADMIN.get(f"{realm}/authentication/flows") if f["alias"] in (alias, alias_k1)]
        for f in flows:
            ADMIN.call("DELETE", f"{realm}/authentication/flows/{f['id']}")


ENROLL = "rs-wa-enroll"
# Prioritas di korporat.json (A32-T6): sesudah UPDATE_PASSWORD (40), sebelum CONFIGURE_RECOVERY_AUTHN_CODES (48).
ENROLL_PRIORITAS = 45
SUBJEK_NOMOR_TERDAFTAR = "Nomor WhatsApp akun Ruang Sehat Anda telah didaftarkan"
TEKS_ENROLL_DITOLAK = "tidak dapat dipakai untuk mendaftarkan nomor WhatsApp"
# Halaman penolakan rs-wa-account-guard (tema korporat, KEPUTUSAN-837); satu teks per mode.
TEKS_PENJAGA_SESI = "Akun ini belum dapat dipakai untuk masuk."
TEKS_PENJAGA_RESET = "Password tidak dapat diatur ulang lewat tautan ini saat ini."
TEKS_ENROLL_TERKUNCI = "Terlalu banyak percobaan yang salah"
# expiredActionMessage tema dasar Keycloak 26.8.2 (messages_id.properties), dipakai checkTokenWasNotUsedYet (SRC-1601).
TEKS_TAUTAN_TERPAKAI = "Tindakan kedaluwarsa"
# cookieNotFoundMessage tema dasar Keycloak 26.8.2: sesi autentikasi hilang dan tanpa cookie KC_RESTART (SRC-1603).
TEKS_KUKI_TIDAK_ADA = "Kuki log masuk mulai ulang tidak ditemukan"


def langkah_enroll(r):
    """Langkah layar rs-wa-enroll (atribut data-rs-wa-step formulir) atau None bila bukan halaman enroll."""
    m = re.search(r'id="kc-rs-wa-enroll-form"[^>]*data-rs-wa-step="([a-z]+)"', r.body or "")
    return m.group(1) if m else None


def kirim_enroll(b, r, data):
    f = k.Page(r.body).form("kc-rs-wa-enroll-form")
    if not f:
        raise RuntimeError("formulir rs-wa-enroll tidak ditemukan")
    time.sleep(JEDA)
    return ikuti(b, b.open(f["action"], data))


def selesaikan_tawaran_kode(b, r, realm, user):
    """Tawaran kode pemulihan rs-wa-enroll: lewati pada mode opsional, atau buat lalu konfirmasi pada mode wajib
    (KODE_PEMULIHAN_WAJIB, KEPUTUSAN-664, KEPUTUSAN-1341)."""
    if realm in KODE_PEMULIHAN_WAJIB:
        r = kirim_enroll(b, r, {"recovery-codes": "create"})
        return simpan_kode_pemulihan(b, r, user) or r
    return kirim_enroll(b, r, {"recovery-codes": "skip"})


def cek_wa_enroll(realm):
    """A32-T5 (ADR-032 butir 6, 7.1, 7.3; KEPUTUSAN-758, 759, 772, 783, 798-800) atas Keycloak, otp-relay, dan relay
    email nyata, sejak A32-T6 dengan required action rs-wa-enroll, atribut, dan alur browser resmi realm. Klien uji
    publik tanpa override alur dihapus di akhir."""
    print(f"== [{realm}] pendaftaran nomor WhatsApp rs-wa-enroll di realm (A32-T5, A32-T6)")
    tag = secrets.token_hex(3)
    alias = f"t31-wae-{tag}"
    redirect = "http://127.0.0.1/uji-wa-enroll-callback"
    klien_id = None
    salah = "ZZZZZZ" if OTP_KODE != "ZZZZZZ" else "YYYYYY"
    try:
        rep = ADMIN.get(f"{realm}/authentication/required-actions/{ENROLL}")
        periksa(rep.get("enabled") is True and rep.get("priority") == ENROLL_PRIORITAS and not rep.get("config"),
                f"[{realm}] rs-wa-enroll terdaftar dari realm-as-code: aktif, prioritas sesudah UPDATE_PASSWORD, tanpa konfigurasi", str(rep))
        r = ADMIN.call("POST", f"{realm}/clients", {
            "clientId": alias, "publicClient": True, "standardFlowEnabled": True, "directAccessGrantsEnabled": False,
            "redirectUris": [redirect], "attributes": {"pkce.code.challenge.method": "S256"}})
        if not periksa(r.status == 201, f"[{realm}] klien uji login WhatsApp tanpa override alur dibuat", f"HTTP {r.status}"):
            return
        klien_id = r.location.rsplit("/", 1)[1]
        kl = {"client_id": alias, "redirect": redirect, "secret": None}

        def kode_klien(r):
            if r.status in (302, 303) and (r.location or "").startswith(redirect):
                return urllib.parse.parse_qs(urllib.parse.urlsplit(r.location).query).get("code", [None])[0]
            return None

        def user(nama, terverifikasi=True, **attr):
            u = UserUji(realm, nama, email_terverifikasi=terverifikasi)
            if attr:
                rep = ADMIN.get(f"{realm}/users/{u.id}")
                rep["attributes"] = {a: [v] for a, v in attr.items()}
                if ADMIN.call("PUT", f"{realm}/users/{u.id}", rep).status != 204:
                    raise RuntimeError("atribut user uji tidak tersimpan")
            return u

        def atribut(u):
            return {a: v[0] for a, v in (ADMIN.get(f"{realm}/users/{u.id}").get("attributes") or {}).items() if v}

        def tautan(u, aksi):
            sebelum = daftar_email()
            r = ADMIN.call("PUT", f"{realm}/users/{u.id}/execute-actions-email?lifespan=3600", aksi)
            if not periksa(r.status == 204, f"[{realm}] tautan {'+'.join(a[:6] for a in aksi)} dikirim (204)", f"HTTP {r.status} {r.body[:200]}"):
                return None
            _, raw = baca_email(sebelum)
            return tautan_atur_ulang(raw) if raw else None

        def buka(b, link, password_baru=None):
            """Buka tautan, ikuti konfirmasi token aksi, isi ubah password bila diminta; berhenti di halaman lain."""
            return lanjutkan(b, ikuti(b, b.open(link)), password_baru)

        def lanjutkan(b, r, password_baru=None):
            for _ in range(6):
                p = k.Page(r.body)
                lanjut = [hh for _, hh in p.links if "action-token" in (hh or "")]
                if p.form("kc-passwd-update-form") and password_baru:
                    f = p.form("kc-passwd-update-form")
                    time.sleep(JEDA)
                    r = ikuti(b, b.open(f["action"], dict(f["inputs"], **{"password-new": password_baru, "password-confirm": password_baru})))
                    password_baru = None
                elif lanjut and not p.form("kc-rs-wa-enroll-form") and not p.form("kc-passwd-update-form"):
                    r = ikuti(b, b.open(html.unescape(lanjut[0])))
                else:
                    break
            return r

        def tanpa_sesi(b, u, nama):
            periksa(ADMIN.get(f"{realm}/users/{u.id}/sessions") == [] and not any(n == "KEYCLOAK_IDENTITY" for _, n in b.cookies),
                    f"[{realm}] {nama}: tidak ada sesi pengguna dan cookie KEYCLOAK_IDENTITY sesudah tautan (syarat A32-T6 butir 4)")

        def login_wa(u, password):
            b, verifier, r = mulai(realm, klien=kl)
            r = kirim_password(b, r, u.email, password)
            if k.Page(r.body).form("kc-rs-wa-otp-form"):
                _, _, r = kirim_kode_wa(b, r, OTP_KODE)
            return b, kode_klien(r)

        # 1. Aktivasi: nomor pending tampil 4 digit, dikoreksi HR, kode salah lalu benar, email, tawaran, tanpa sesi.
        nomor_pending, nomor_baru = nomor_uji(), nomor_uji()
        u = user("wae-aktif", terverifikasi=False, rs_wa_phone_pending=nomor_pending)
        link = tautan(u, ["VERIFY_EMAIL", "UPDATE_PASSWORD", ENROLL])
        if periksa(link is not None, f"[{realm}] email tautan aktivasi memuat tautan token aksi"):
            sandi = "Aktivasi-" + secrets.token_urlsafe(12)
            b = k.Browser(BASE)
            r = buka(b, link)
            # KEPUTUSAN-759 (b): POST langsung ke rs-wa-enroll sebelum UPDATE_PASSWORD selesai tidak memanggil relay.
            f = k.Page(r.body).form("kc-passwd-update-form")
            # N1 review ulang ee426e3: formulir aktivasi realm korporat mengirim logout-sessions=on tersembunyi (tanpa
            # kotak pilihan). UpdatePassword lalu memanggil AuthenticatorUtil.logoutOtherSessions, yang juga menghapus
            # sesi autentikasi lain milik pengguna, termasuk sesi tautan ganda (bagian 3b, TD-181, SRC-1603).
            periksa(f is not None and f["inputs"].get("logout-sessions") == "on" and 'id="rs-logout-sessions"' in r.body
                    and 'type="checkbox"' not in r.body,
                    f"[{realm}] aktivasi: formulir ubah password mengirim logout-sessions=on tersembunyi",
                    str(f["inputs"].get("logout-sessions") if f else None))
            if periksa(f is not None, f"[{realm}] aktivasi: ubah password tampil sebelum pendaftaran nomor"):
                sebelum = jumlah_tantangan_relay()
                u_aksi = urllib.parse.urlsplit(k.unescape(f["action"]))
                q = urllib.parse.parse_qs(u_aksi.query)
                q["execution"] = [ENROLL]
                time.sleep(JEDA)
                r2 = ikuti(b, b.open(urllib.parse.urlunsplit(u_aksi._replace(query=urllib.parse.urlencode(q, doseq=True))),
                                     {"send": "1", "phone": "0812" + nomor_baru[6:]}))
                periksa(jumlah_tantangan_relay() == sebelum and langkah_enroll(r2) is None and "rs_wa_phone" not in atribut(u),
                        f"[{realm}] aktivasi: kirim kode ke rs-wa-enroll sebelum ubah password tidak memanggil relay (KEPUTUSAN-759 b)")
                r = r2
            r = lanjutkan(b, r, sandi)
            periksa(langkah_enroll(r) == "confirm" and nomor_pending[-4:] in r.body and nomor_pending not in r.body
                    and nomor_pending[3:] not in r.body,
                    f"[{realm}] aktivasi: sesudah ubah password, nomor pending tampil hanya 4 digit terakhir (KEPUTUSAN-772)",
                    str(langkah_enroll(r)))
            periksa(langkah_enroll(r) is not None and tanpa_coba_cara_lain(r),
                    f"[{realm}] R-3: halaman rs-wa-enroll tanpa tautan 'Coba cara lain'")
            r = kirim_enroll(b, r, {"edit": "1"})
            periksa(langkah_enroll(r) == "input", f"[{realm}] aktivasi: 'Ubah nomor' membuka isian nomor kosong")
            sebelum = jumlah_tantangan_relay()
            r = kirim_enroll(b, r, {"send": "1", "phone": "+65 8123 4567"})
            periksa(langkah_enroll(r) == "input" and "hanya nomor Indonesia" in k.unescape(r.body) and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] aktivasi: nomor luar +62 ditolak tanpa panggilan relay")
            r = kirim_enroll(b, r, {"send": "1", "phone": "0" + nomor_baru[3:]})
            periksa(langkah_enroll(r) == "code" and jumlah_tantangan_relay() == sebelum + 1 and nomor_baru[-4:] in r.body
                    and nomor_baru[3:] not in r.body,
                    f"[{realm}] aktivasi: kode diminta ke otp-relay untuk nomor baru, layar tanpa nomor lengkap")
            periksa(langkah_enroll(r) == "code" and tanpa_coba_cara_lain(r),
                    f"[{realm}] R-3: halaman kode rs-wa-enroll tanpa tautan 'Coba cara lain'")
            if realm == "korporat":
                cek_kode_kotak(realm, r.body, galat=False, nama="aktivasi: langkah kode rs-wa-enroll")
            a = atribut(u)
            periksa(a.get("rs_wa_phone_pending") == nomor_baru and "rs_wa_phone" not in a,
                    f"[{realm}] aktivasi: nomor diketik menggantikan pending sesudah relay menerima, belum faktor")
            r = kirim_enroll(b, r, {"otp": salah})
            time.sleep(1)
            periksa(langkah_enroll(r) == "code" and percobaan_gagal(realm, u.id).get("numFailures") == 1 and "rs_wa_phone" not in atribut(u),
                    f"[{realm}] aktivasi: kode salah ditolak dan dihitung brute force per akun (KEPUTUSAN-758 butir 2)")
            sebelum_email = daftar_email()
            r = kirim_enroll(b, r, {"otp": OTP_KODE.lower()})
            a = atribut(u)
            periksa(a.get("rs_wa_phone") == nomor_baru and "rs_wa_phone_pending" not in a and "rs_wa_recovery_bound_at" not in a,
                    f"[{realm}] aktivasi: kode benar menulis rs_wa_phone dan menghapus pending", str(sorted(a)))
            _, raw = baca_email(sebelum_email)
            if periksa(raw is not None, f"[{realm}] aktivasi: email pemberitahuan nomor terdaftar terkirim (KEPUTUSAN-783)"):
                subjek, isi = teks_email(raw)
                periksa(subjek == SUBJEK_NOMOR_TERDAFTAR and nomor_baru[-4:] in isi and nomor_baru not in isi
                        and nomor_baru[3:] not in isi and OTP_KODE not in isi and "action-token" not in isi,
                        f"[{realm}] aktivasi: email hanya memuat 4 digit terakhir, tanpa nomor lengkap, kode, atau tautan", subjek)
            wajib = realm in KODE_PEMULIHAN_WAJIB
            if wajib:
                # EN-17 (KEPUTUSAN-664: kode pemulihan wajib untuk staf termasuk tenaga kesehatan; KEPUTUSAN-1341).
                periksa(langkah_enroll(r) == "offer" and "kc-rs-wa-codes" in r.body and "kc-rs-wa-skip" not in r.body,
                        f"[{realm}] aktivasi: kode pemulihan wajib ditawarkan tanpa tombol lewati (KEPUTUSAN-664)")
                r = kirim_enroll(b, r, {"recovery-codes": "skip"})
                periksa(langkah_enroll(r) == "offer" and "recovery-authn-codes" not in [c[0] for c in kredensial(realm, u.id)],
                        f"[{realm}] aktivasi: 'lewati' yang dikirim paksa ditolak, tawaran tampil lagi tanpa kode pemulihan")
                r = selesaikan_tawaran_kode(b, r, realm, u)
                periksa(r.status == 200 and langkah_enroll(r) is None and kode_klien(r) is None
                        and k.Page(r.body).form("kc-recovery-codes-settings-form") is None,
                        f"[{realm}] aktivasi: kode pemulihan dikonfirmasi, alur ditutup di halaman info", f"HTTP {r.status}")
            else:
                periksa(langkah_enroll(r) == "offer" and "kc-rs-wa-codes" in r.body and "kc-rs-wa-skip" in r.body,
                        f"[{realm}] aktivasi: kode pemulihan ditawarkan, dapat dilewati (ADR-032 butir 7.1)")
                r = kirim_enroll(b, r, {"recovery-codes": "skip"})
                periksa(langkah_enroll(r) is None and r.status == 200 and kode_klien(r) is None,
                        f"[{realm}] aktivasi: lewati menutup alur di halaman info", f"HTTP {r.status}")
            tanpa_sesi(b, u, "aktivasi")
            jenis = sorted(x["type"] for x in ADMIN.get(f"{realm}/users/{u.id}/credentials"))
            info = ADMIN.get(f"{realm}/users/{u.id}")
            harap = ["password", "recovery-authn-codes"] if wajib else ["password"]
            periksa(jenis == harap and info.get("emailVerified") is True and not info.get("requiredActions"),
                    f"[{realm}] aktivasi: email terverifikasi, kredensial {harap}, tanpa required action tersisa", f"{jenis}")
            ev = ADMIN.get(f"{realm}/events?user={u.id}&max=50") or []
            periksa(any(e.get("type") == "UPDATE_CREDENTIAL" and (e.get("details") or {}).get("credential_type") == "rs-wa-phone" for e in ev),
                    f"[{realm}] aktivasi: event UPDATE_CREDENTIAL credential_type=rs-wa-phone (E-04)")
            periksa(not any(OTP_KODE in json.dumps(e) or "+62" in json.dumps(e) for e in ev), f"[{realm}] aktivasi: event tanpa kode dan nomor")
            r = buka(k.Browser(BASE), link)
            # Token sekali pakai dicabut saat alur selesai; pembukaan ulang gagal di checkTokenWasNotUsedYet dengan
            # pesan expiredActionMessage (SRC-1601), bukan karena halaman lain.
            periksa(langkah_enroll(r) is None and k.Page(r.body).form("kc-passwd-update-form") is None
                    and TEKS_TAUTAN_TERPAKAI in k.unescape(r.body) and TEKS_ENROLL_DITOLAK not in k.unescape(r.body),
                    f"[{realm}] tautan aktivasi yang sudah dipakai ditolak dengan pesan tindakan kedaluwarsa (isOneTimeAction)",
                    f"HTTP {r.status}")
            b2, code = login_wa(u, sandi)
            periksa(code is not None, f"[{realm}] sesudah aktivasi, login password + kode WhatsApp ke nomor terdaftar berhasil")

        # 2. Tautan aktivasi dikirim ulang ke akun yang sudah bernomor: ditolak, password tidak berubah (KEPUTUSAN-759 b).
        u = user("wae-ulang", rs_wa_phone=nomor_uji())
        link = tautan(u, ["VERIFY_EMAIL", "UPDATE_PASSWORD", ENROLL])
        if link:
            sebelum = jumlah_tantangan_relay()
            pw_awal = [c.get("createdDate") for c in ADMIN.get(f"{realm}/users/{u.id}/credentials") if c["type"] == "password"]
            b = k.Browser(BASE)
            r = buka(b, link, "Ganti-" + secrets.token_urlsafe(12))
            pw_akhir = [c.get("createdDate") for c in ADMIN.get(f"{realm}/users/{u.id}/credentials") if c["type"] == "password"]
            periksa(TEKS_ENROLL_DITOLAK in k.unescape(r.body) and k.Page(r.body).form("kc-passwd-update-form") is None
                    and langkah_enroll(r) is None and pw_awal == pw_akhir and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] tautan ke akun yang sudah bernomor: halaman ditolak, password tetap, relay diam")
            tanpa_sesi(b, u, "tautan ke akun bernomor")

        # 3. Tautan hanya rs-wa-enroll tanpa pemulihan menunggu (bukan aktivasi, bukan pemulihan): ditolak.
        u = user("wae-tanpa-up")
        link = tautan(u, [ENROLL])
        if link:
            sebelum = jumlah_tantangan_relay()
            b = k.Browser(BASE)
            r = buka(b, link)
            periksa(TEKS_ENROLL_DITOLAK in k.unescape(r.body) and langkah_enroll(r) is None and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] tautan rs-wa-enroll tanpa ubah password dan tanpa pemulihan: ditolak, relay diam")

        # 3b. Kirim ulang dan dua sesi tautan (KEPUTUSAN-759 c, F3 review kode dan F2 review keamanan b791857).
        # Kirim ulang membuat token baru dan TIDAK mencabut token lama (KEPUTUSAN-803, SRC-1602): keduanya berlaku sampai
        # exp masing-masing. Sesudah aktivasi selesai di satu sesi, tautan lama yang dibuka baru ditolak rs-wa-enroll
        # tanpa mengubah password. Sesi tautan lain yang sudah berada di formulir ubah password (dugaan F2 review
        # keamanan) dihapus saat sesi A mengirim password: logout-sessions=on tersembunyi -> UpdatePassword ->
        # AuthenticatorUtil.logoutOtherSessions -> removeRootAuthenticationSessionsByAuthenticatedUser (SRC-1603). Kiriman
        # B lalu berakhir di cookie tidak ditemukan (atau mulai ulang login), bukan penolakan rs-wa-enroll (TD-181).
        nomor_ganda = nomor_uji()
        u = user("wae-ganda", terverifikasi=False, rs_wa_phone_pending=nomor_ganda)
        link_lama = tautan(u, ["VERIFY_EMAIL", "UPDATE_PASSWORD", ENROLL])
        link_baru = tautan(u, ["VERIFY_EMAIL", "UPDATE_PASSWORD", ENROLL])
        if link_lama and link_baru:
            periksa(link_lama != link_baru, f"[{realm}] kirim ulang: tautan baru berbeda dari tautan lama")
            b_lama = k.Browser(BASE)
            r_lama = buka(b_lama, link_lama)
            t_form_lama = time.time()
            periksa(k.Page(r_lama.body).form("kc-passwd-update-form") is not None,
                    f"[{realm}] kirim ulang tidak membatalkan tautan lama: tautan lama masih membuka ubah password (KEPUTUSAN-803)")
            sandi_a = "Aktivasi-" + secrets.token_urlsafe(12)
            b_a = k.Browser(BASE)
            r = buka(b_a, link_baru, sandi_a)
            if langkah_enroll(r) == "confirm":
                r = kirim_enroll(b_a, r, {"send": "1"})
                r = kirim_enroll(b_a, r, {"otp": OTP_KODE})
                if langkah_enroll(r) == "offer":
                    r = selesaikan_tawaran_kode(b_a, r, realm, u)
            periksa(atribut(u).get("rs_wa_phone") == nomor_ganda and kode_klien(r) is None,
                    f"[{realm}] dua tautan: aktivasi selesai lewat tautan baru, nomor terikat")
            pw_aktif = [c.get("createdDate") for c in ADMIN.get(f"{realm}/users/{u.id}/credentials") if c["type"] == "password"]
            # Tautan lama dibuka di peramban baru sesudah aktivasi: penjaga BLOCKED, password tetap.
            b_c = k.Browser(BASE)
            r_c = buka(b_c, link_lama, "Ganti-" + secrets.token_urlsafe(12))
            pw_c = [c.get("createdDate") for c in ADMIN.get(f"{realm}/users/{u.id}/credentials") if c["type"] == "password"]
            periksa(TEKS_ENROLL_DITOLAK in k.unescape(r_c.body) and k.Page(r_c.body).form("kc-passwd-update-form") is None
                    and pw_c == pw_aktif and kode_klien(r_c) is None,
                    f"[{realm}] tautan lama dibuka sesudah aktivasi: ditolak, password tetap (KEPUTUSAN-759 b)")
            tanpa_sesi(b_c, u, "tautan lama sesudah aktivasi")
            _, code_c = login_wa(u, sandi_a)
            periksa(code_c is not None and ADMIN.call("POST", f"{realm}/users/{u.id}/logout").status == 204,
                    f"[{realm}] sesudah tautan lama ditolak, password aktivasi tetap berlaku (login lalu sesi dicabut admin)")
            # Sesi tautan lama yang sudah di formulir ubah password sebelum aktivasi selesai.
            sebelum = jumlah_tantangan_relay()
            sandi_b = "Basi-" + secrets.token_urlsafe(12)
            jeda_lama = time.time() - t_form_lama
            r_lama = lanjutkan(b_lama, r_lama, sandi_b)
            a = atribut(u)
            galat = [(e.get("type"), e.get("error")) for e in (ADMIN.get(f"{realm}/events?max=20") or [])
                     if e.get("error")][:3]
            isi_b = k.unescape(r_lama.body or "")
            hasil_b = ("kuki" if r_lama.status == 400 and TEKS_KUKI_TIDAK_ADA in isi_b
                       else "mulai ulang" if k.Page(r_lama.body).form("kc-form-login") is not None else None)
            periksa(hasil_b is not None and TEKS_ENROLL_DITOLAK not in isi_b and kode_klien(r_lama) is None
                    and langkah_enroll(r_lama) is None and a.get("rs_wa_phone") == nomor_ganda and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] sesi tautan lama sesudah aktivasi di sesi lain: sesi autentikasinya sudah dihapus (cookie tidak ditemukan "
                    f"atau mulai ulang), bukan penolakan rs-wa-enroll; nomor tetap, relay diam, tanpa code=",
                    f"HTTP {r_lama.status} hasil={hasil_b} galat={pesan_galat(r_lama)!r}")
            print(f"  INFO [{realm}] sesi tautan lama: POST ubah password {jeda_lama:.0f} detik sesudah formulir dimuat, "
                  f"HTTP {r_lama.status}, hasil {hasil_b}, event galat realm terakhir {galat}")
            tanpa_sesi(b_lama, u, "sesi tautan lama sesudah aktivasi di sesi lain")
            _, code_b = login_wa(u, sandi_b)
            _, code_a = login_wa(u, sandi_a)
            periksa(code_b is None and code_a is not None,
                    f"[{realm}] sesi tautan lama yang sudah di formulir ubah password tidak mengganti password akun yang sudah aktif",
                    f"password sesi lama berlaku={code_b is not None}, password aktivasi berlaku={code_a is not None}")
            rep_realm = ADMIN.get(realm)
            umur = max(rep_realm.get("accessCodeLifespanLogin") or 0, rep_realm.get("accessCodeLifespanUserAction") or 0,
                       rep_realm.get("accessCodeLifespan") or 0)
            periksa(0 < umur <= 1800, f"[{realm}] batas waktu terburuk TD-181: umur sesi autentikasi realm paling lama 30 menit",
                    f"{umur} detik")

        # 4. Pemulihan: password saat ini wajib (salah dihitung), nomor baru terikat, pending dan penanda pemulihan.
        nomor_lama, nomor_pulih = nomor_uji(), nomor_uji()
        u = user("wae-pulih", rs_wa_phone=nomor_lama, rs_wa_reset_pending=NIAT_PULIH)
        link = tautan(u, [ENROLL])
        if link:
            b = k.Browser(BASE)
            r = buka(b, link)
            periksa(langkah_enroll(r) == "password" and nomor_lama[-4:] not in r.body,
                    f"[{realm}] pemulihan: langkah pertama password saat ini")
            sebelum = jumlah_tantangan_relay()
            r = kirim_enroll(b, r, {"send": "1", "phone": "0" + nomor_pulih[3:]})
            periksa(langkah_enroll(r) == "password" and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] pemulihan: kirim kode sebelum password saat ini ditolak tanpa panggilan relay")
            r = kirim_enroll(b, r, {"password": "Salah-" + secrets.token_hex(6)})
            time.sleep(1)
            periksa(langkah_enroll(r) == "password" and "Password tidak sesuai" in k.unescape(r.body)
                    and percobaan_gagal(realm, u.id).get("numFailures") == 1,
                    f"[{realm}] pemulihan: password salah ditolak dan dihitung brute force")
            r = kirim_enroll(b, r, {"password": u.password})
            periksa(langkah_enroll(r) == "input", f"[{realm}] pemulihan: password benar membuka isian nomor baru")
            r = kirim_enroll(b, r, {"send": "1", "phone": nomor_pulih})
            sebelum_email = daftar_email()
            r = kirim_enroll(b, r, {"otp": OTP_KODE})
            a = atribut(u)
            waktu = a.get("rs_wa_recovery_bound_at") or ""
            periksa(a.get("rs_wa_phone") == nomor_pulih and "rs_wa_reset_pending" not in a and "rs_wa_phone_pending" not in a
                    and re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", waktu) is not None,
                    f"[{realm}] pemulihan: nomor baru terikat, rs_wa_reset_pending dihapus, rs_wa_recovery_bound_at ditulis (UTC)", str(sorted(a)))
            _, raw = baca_email(sebelum_email)
            if periksa(raw is not None, f"[{realm}] pemulihan: email pemberitahuan terkirim"):
                subjek, isi = teks_email(raw)
                periksa(nomor_pulih[-4:] in isi and nomor_pulih[3:] not in isi and "Pemulihan akses" in isi,
                        f"[{realm}] pemulihan: email menyebut pemulihan dan 4 digit terakhir saja")
            r = kirim_enroll(b, r, {"recovery-codes": "create"})
            periksa(k.Page(r.body).form("kc-recovery-codes-settings-form") is not None,
                    f"[{realm}] pemulihan: pilihan buat kode pemulihan membuka halaman kode pemulihan bawaan")
            # F5 review kode b791857: aksi bawaan diselesaikan (konfirmasi), baru diperiksa tidak ada sesi.
            r = simpan_kode_pemulihan(b, r, u)
            jenis = sorted(x["type"] for x in ADMIN.get(f"{realm}/users/{u.id}/credentials"))
            periksa(r is not None and r.status == 200 and kode_klien(r) is None and langkah_enroll(r) is None
                    and k.Page(r.body).form("kc-recovery-codes-settings-form") is None and "recovery-authn-codes" in jenis,
                    f"[{realm}] pemulihan: kode pemulihan dikonfirmasi, alur ditutup di halaman info tanpa kode otorisasi",
                    f"HTTP {getattr(r, 'status', None)} {jenis}")
            tanpa_sesi(b, u, "pemulihan sesudah kode pemulihan dikonfirmasi")

        # 5. Syarat A32-T6 butir 5: sesi SSO lalu pemulihan menunggu diset. Tanpa logout admin, penjaga rs-wa-enroll
        # menutup alur SSO (tanpa kode otorisasi); logout admin mencabut sesi sehingga cookie tidak berlaku lagi.
        u = user("wae-sso", rs_wa_phone=nomor_uji())
        b, code = login_wa(u, u.password)
        if periksa(code is not None, f"[{realm}] SSO: login WhatsApp pertama berhasil"):
            # AIA rs-wa-enroll tidak didukung (TD-157): catatan kc_action dibuang dengan status error (KEPUTUSAN-802),
            # akun lengkap masuk seperti login SSO biasa; tidak ada formulir, relay diam.
            sebelum = jumlah_tantangan_relay()
            _, _, r = mulai(realm, browser=b, klien=kl, ekstra={"kc_action": ENROLL})
            r = ikuti(b, r)
            q = urllib.parse.parse_qs(urllib.parse.urlsplit(r.location or "").query)
            periksa(langkah_enroll(r) is None and jumlah_tantangan_relay() == sebelum and kode_klien(r) is not None
                    and q.get("kc_action_status") == ["error"],
                    f"[{realm}] kc_action=rs-wa-enroll akun lengkap: tanpa pendaftaran nomor, kc_action_status=error (AIA tidak didukung)",
                    f"HTTP {r.status} kc_action_status={q.get('kc_action_status')}")
            rep = ADMIN.get(f"{realm}/users/{u.id}")
            rep["attributes"] = dict(rep.get("attributes") or {}, rs_wa_reset_pending=[NIAT_PULIH])
            ADMIN.call("PUT", f"{realm}/users/{u.id}", rep)
            _, _, r = mulai(realm, browser=b, klien=kl)
            r = ikuti(b, r)
            periksa(kode_klien(r) is None and TEKS_PENJAGA_SESI in k.unescape(r.body) and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] SSO saat pemulihan menunggu: cookie tidak menerbitkan kode otorisasi (penjaga akun, A32-T6)", f"HTTP {r.status}")
            r = ADMIN.call("POST", f"{realm}/users/{u.id}/logout")
            _, _, r2 = mulai(realm, browser=b, klien=kl)
            r2 = ikuti(b, r2)
            periksa(r.status == 204 and ADMIN.get(f"{realm}/users/{u.id}/sessions") == [] and k.Page(r2.body).form("kc-form-login") is not None
                    and kode_klien(r2) is None,
                    f"[{realm}] SSO: logout admin mencabut sesi, cookie lama kembali ke formulir password (syarat A32-T6 butir 5)")

        # 5b. F1 review keamanan b791857: kc_action=rs-wa-enroll di sesi SSO segar (di bawah KC_ACTION_MAX_AGE 300 detik,
        # cookie saja cukup) tidak boleh melewati penjaga. (a) rs_wa_reset_pending diset tanpa logout; (b) rs_wa_phone
        # dihapus admin. Keduanya berakhir di halaman ditolak tanpa code=.
        def ubah_atribut(u, ubah):
            rep = ADMIN.get(f"{realm}/users/{u.id}")
            rep["attributes"] = ubah(dict(rep.get("attributes") or {}))
            return ADMIN.call("PUT", f"{realm}/users/{u.id}", rep).status == 204

        for nama, ubah, harap, ket in (
                ("wae-aia-pulih", lambda a: dict(a, rs_wa_reset_pending=[NIAT_PULIH]),
                 lambda a: a.get("rs_wa_reset_pending") == NIAT_PULIH and "rs_wa_phone" in a, "rs_wa_reset_pending diset tanpa logout"),
                ("wae-aia-tanpa", lambda a: {x: v for x, v in a.items() if x != "rs_wa_phone"},
                 lambda a: "rs_wa_phone" not in a, "rs_wa_phone dihapus admin")):
            u = user(nama, rs_wa_phone=nomor_uji())
            b, code = login_wa(u, u.password)
            if not periksa(code is not None, f"[{realm}] kc_action, {ket}: login WhatsApp pertama berhasil (SSO segar)"):
                continue
            diubah = ubah_atribut(u, ubah)
            a = atribut(u)
            periksa(diubah and harap(a) and ADMIN.get(f"{realm}/users/{u.id}/sessions") != [],
                    f"[{realm}] kc_action, {ket}: atribut diubah, sesi SSO masih ada", str(sorted(a)))
            sebelum = jumlah_tantangan_relay()
            _, _, r = mulai(realm, browser=b, klien=kl, ekstra={"kc_action": ENROLL})
            r = ikuti(b, r)
            periksa(kode_klien(r) is None and not (r.location or "").startswith(redirect)
                    and TEKS_PENJAGA_SESI in k.unescape(r.body or "") and jumlah_tantangan_relay() == sebelum,
                    f"[{realm}] kc_action=rs-wa-enroll, SSO segar, {ket}: halaman penjaga akun tanpa code= (penjaga tidak dilewati)",
                    f"HTTP {r.status} ke klien={(r.location or '').startswith(redirect)}")

        # 6. Lima kode salah mengunci akun; kode benar sesudahnya tidak mengikat nomor.
        u = user("wae-kunci", terverifikasi=False, rs_wa_phone_pending=nomor_uji())
        link = tautan(u, ["VERIFY_EMAIL", "UPDATE_PASSWORD", ENROLL])
        if link:
            b = k.Browser(BASE)
            r = buka(b, link, "Aktivasi-" + secrets.token_urlsafe(12))
            r = kirim_enroll(b, r, {"send": "1"})
            for _ in range(5):
                r = kirim_enroll(b, r, {"otp": salah})
            time.sleep(1)
            bf = percobaan_gagal(realm, u.id)
            periksa(bf.get("disabled") is True and bf.get("numFailures") == 5, f"[{realm}] 5 kode pendaftaran salah mengunci akun", str(bf))
            # F4 review kode b791857: asersi tidak boleh hampa. Halaman masih rs-wa-enroll, kiriman kode benar dan
            # permintaan kode baru ditolak dengan pesan terkunci, relay tidak dipanggil, penghitung tidak berubah.
            periksa(langkah_enroll(r) is not None, f"[{realm}] sesudah terkunci halaman masih rs-wa-enroll", str(langkah_enroll(r)))
            sebelum = jumlah_tantangan_relay()
            r = kirim_enroll(b, r, {"otp": OTP_KODE})
            terkunci_kode = langkah_enroll(r) is not None and TEKS_ENROLL_TERKUNCI in k.unescape(r.body)
            r = kirim_enroll(b, r, {"resend": "1"})
            terkunci_kirim = langkah_enroll(r) is not None and TEKS_ENROLL_TERKUNCI in k.unescape(r.body)
            time.sleep(1)
            bf2 = percobaan_gagal(realm, u.id)
            periksa(terkunci_kode and terkunci_kirim and jumlah_tantangan_relay() == sebelum and bf2.get("numFailures") == 5
                    and "rs_wa_phone" not in atribut(u),
                    f"[{realm}] saat terkunci: kode benar tidak mengikat nomor, kirim ulang ditolak, relay diam, penghitung tetap",
                    f"kode={terkunci_kode} kirim={terkunci_kirim} {bf2}")

        # 7. Email pemberitahuan gagal (SES 503, atau SMTP gagal di mode compose): nomor tidak diikat (KEPUTUSAN-800).
        u = user("wae-surel", terverifikasi=False, rs_wa_phone_pending=nomor_uji())
        link = tautan(u, ["VERIFY_EMAIL", "UPDATE_PASSWORD", ENROLL])
        if link:
            b = k.Browser(BASE)
            r = buka(b, link, "Aktivasi-" + secrets.token_urlsafe(12))
            r = kirim_enroll(b, r, {"send": "1"})
            # Mode relay: tiruan SES menjawab 503. Mode compose (penangkap SMTP, TD-200): SMTP realm sementara ke port
            # tertutup di namespace Keycloak, sehingga pengiriman pemberitahuan gagal di tingkat SMTP.
            smtp_sebelum = None
            if EMAIL_MODE == "relay":
                ses_mode(503)
            else:
                smtp_sebelum = ADMIN.get(realm).get("smtpServer") or {}
                ADMIN.call("PUT", realm, {"smtpServer": dict(smtp_sebelum, port="1")})
            try:
                r = kirim_enroll(b, r, {"otp": OTP_KODE})
            finally:
                if smtp_sebelum is None:
                    ses_mode(200)
                else:
                    ADMIN.call("PUT", realm, {"smtpServer": smtp_sebelum})
            a = atribut(u)
            periksa("rs_wa_phone" not in a and "rs_wa_phone_pending" in a and "belum dapat didaftarkan" in k.unescape(r.body),
                    f"[{realm}] email pemberitahuan gagal: nomor tidak diikat, pesan gagal simpan", str(sorted(a)))

        # 8. Relay mati saat kirim kode: pesan belum terkirim, nomor diketik tidak disimpan, tidak ada jalan pintas.
        u = user("wae-relay", terverifikasi=False)
        link = tautan(u, ["VERIFY_EMAIL", "UPDATE_PASSWORD", ENROLL])
        if link:
            b = k.Browser(BASE)
            r = buka(b, link, "Aktivasi-" + secrets.token_urlsafe(12))
            periksa(langkah_enroll(r) == "input", f"[{realm}] tanpa nomor pending: isian nomor kosong")
            r_log = docker_out("logs", OTP_RELAY)
            start_awal = (r_log.stdout + r_log.stderr).count("mfa_relay_started")
            docker_out("stop", "-t", "2", OTP_RELAY)
            try:
                r = kirim_enroll(b, r, {"send": "1", "phone": nomor_uji()})
                periksa(langkah_enroll(r) == "input" and "Kode belum dapat dikirim" in k.unescape(r.body)
                        and "rs_wa_phone_pending" not in atribut(u),
                        f"[{realm}] relay mati: kode belum terkirim, nomor diketik tidak disimpan")
                r = kirim_enroll(b, r, {"otp": OTP_KODE})
                periksa("rs_wa_phone" not in atribut(u), f"[{realm}] relay mati: kode tetap demo tidak mengikat nomor")
            finally:
                docker_out("start", OTP_RELAY)
                periksa(tunggu_relay_otp(start_awal + 1), f"[{realm}] otp-relay hidup lagi sesudah uji relay mati")

        # 9. Log Keycloak dan otp-relay tanpa kode atau nomor uji skenario ini.
        log_kc = docker_out("logs", KC_CONTAINER)
        log_relay = docker_out("logs", OTP_RELAY)
        semua_log = log_kc.stdout + log_kc.stderr + log_relay.stdout + log_relay.stderr
        bocor = [n for n, v in (("kode", OTP_KODE), ("nomor pending", nomor_pending), ("nomor baru", nomor_baru),
                                ("nomor baru tanpa +", nomor_baru[1:]), ("nomor pulih", nomor_pulih),
                                ("nomor tautan ganda", nomor_ganda)) if v in semua_log]
        periksa(bocor == [], f"[{realm}] rs-wa-enroll: log Keycloak dan otp-relay tanpa kode dan nomor", str(bocor))
    finally:
        if klien_id:
            ADMIN.call("DELETE", f"{realm}/clients/{klien_id}")


# ------------------------------------------------------------------ A32-T6: faktor kedua WhatsApp di realm korporat

# Sama dengan HR_ACTIVATION_ACTIONS apps/rs-backend (idp_domain.rs); dicocokkan teks sumbernya di cek_alur_wa.
AKSI_AKTIVASI_HR = ["VERIFY_EMAIL", "UPDATE_PASSWORD", "rs-wa-enroll"]
# US-208 TD-102: undangan admin lewat worker IdP = ADMIN_ACTIVATION_ACTIONS backend (= keycloak::ACTIVATION_ACTIONS).
AKSI_AKTIVASI_ADMIN = ["VERIFY_EMAIL", "UPDATE_PASSWORD", "CONFIGURE_TOTP"]
ALUR_TERIKAT = ("browserFlow", "resetCredentialsFlow", "directGrantFlow")
# Kunci pesan Keycloak 26.8.2 halaman 400 subalur faktor REQUIRED tanpa faktor (Messages.CREDENTIAL_SETUP_REQUIRED).
TEKS_SETUP_400 = ("credentialSetupRequired", "Cannot login, credential setup required")


# ------------------------------------------------------------------------- reverse OTP (ADR-037, CR-062 R5, TD-772)
# Dijalankan hanya bila KC_CHECK_WA_MODE=reverse (keycloak-check.sh ephemeral menyalakan factor-mode=reverse di Keycloak
# dan OTP_INBOUND=simulator di otp-relay). Stack uji tanpa nomor bisnis: tidak ada tautan wa.me sama sekali, jadi token
# tidak boleh muncul di HTML dalam bentuk apa pun; pesan masuk dikirim lewat panel simulator dengan teks yang disusun
# provider dari catatan sesi (token tidak pernah dibaca test ini).

WA_MODE = os.environ.get("KC_CHECK_WA_MODE") or "outbound"
if WA_MODE not in ("outbound", "reverse"):
    print("KC_CHECK_WA_MODE hanya outbound atau reverse", file=sys.stderr)
    sys.exit(2)
# Bentuk token reverse (relay reverse::ALPHABET): huruf besar-kecil bebas, sama dengan pencocokan relay.
TOKEN_RV = re.compile(r"RS-[2-9A-HJKMNP-Z]{10}", re.I)
TEKS_TIDAK_BERLAKU = "Verifikasi ini tidak berlaku lagi"
JEDA_KODE_BARU = 31  # ADR-037 butir 9: jeda "Buat kode baru" 30 detik


def kirim_rv(b, r, data, form_id="kc-rs-wa-kirim-form"):
    """Kirim formulir halaman reverse (`kc-rs-wa-kirim-form` atau panel `kc-rs-wa-simulator`) dengan isian `data`."""
    f = k.Page(r.body).form(form_id)
    if not f:
        raise RuntimeError(f"formulir {form_id} tidak ditemukan")
    time.sleep(JEDA)
    return ikuti(b, b.open(f["action"], data))


def simulasi_rv(b, r, pengirim, teks=""):
    """Panel simulator demo: pesan dari `pengirim`; teks kosong = pesan benar disusun provider."""
    return kirim_rv(b, r, {"simulate": "1", "sim_sender": pengirim, "sim_text": teks}, "kc-rs-wa-simulator")


def halaman_rv(r):
    """(formulir kirim ada, tujuan data-rs-wa-tujuan, tantangan aktif, panel simulator ada)."""
    p = k.Page(r.body or "")
    m = re.search(r'id="kc-rs-wa-kirim-form"[^>]*data-rs-wa-tujuan="([a-z]+)"', r.body or "")
    return (p.form("kc-rs-wa-kirim-form") is not None, m.group(1) if m else None,
            'data-rs-wa-aktif="true"' in (r.body or ""), p.form("kc-rs-wa-simulator") is not None)


def periksa_tanpa_token(realm, r, nama, nomor):
    """Kode tersembunyi ([USER] 2026-12-19 10:18): tanpa nomor bisnis tidak ada wa.me dan token tidak ada di HTML; nomor
    lengkap tidak pernah dirender, hanya empat digit terakhir."""
    body = r.body or ""
    periksa(not TOKEN_RV.search(body) and "wa.me" not in body and 'id="kc-rs-wa-kirim"' not in body,
            f"[{realm}] {nama}: token reverse tidak ada di HTML (tanpa nomor bisnis: tanpa tautan wa.me)")
    periksa(nomor not in body and nomor[1:] not in body and nomor[-4:] in teks_halaman(r),
            f"[{realm}] {nama}: hanya empat digit terakhir nomor yang tampil")


def galat_seragam(realm, r, nama, nomor):
    t = k.Page(r.body or "").text("kc-rs-wa-error") or ""
    periksa(TEKS_TIDAK_BERLAKU in t and nomor[-4:] in t and not re.search(r"pengirim|nomor lain|kedaluwarsa|dipakai", t, re.I),
            f"[{realm}] {nama}: pesan seragam tidak berlaku, tanpa menyebut penyebab", t[:200])


def tombol_utama_kode_baru(realm, r, nama):
    """TD-773: tantangan tidak aktif = Buat kode baru tombol utama; tidak ada tombol periksa."""
    m = re.search(r'<button id="kc-rs-wa-restart"[^>]*class="([^"]*)"', r.body or "")
    kelas = m.group(1) if m else ""
    periksa(("rs-tombol--utama" in kelas or "pf-m-primary" in kelas) and 'id="kc-login"' not in (r.body or ""),
            f"[{realm}] {nama}: Buat kode baru menjadi tombol utama (TD-773)", kelas)


def gagal_bf(realm, uid):
    return int(percobaan_gagal(realm, uid).get("numFailures") or 0)


def cek_wa_reverse_login(realm):
    """Login dengan reverse OTP: kode tersembunyi, pengirim salah ditolak seragam dan dihitung brute force, tantangan
    tertutup tidak dapat dipakai lagi, jeda buat kode baru, sesi lain menggantikan tantangan, sukses dengan amr wa_otp,
    kiriman ulang tidak menerbitkan kode baru."""
    print(f"== [{realm}] reverse OTP: login (ADR-037, TD-772)")
    u = user_wa(realm, "rv")
    lain = nomor_uji()
    while lain == u.nomor:
        lain = nomor_uji()
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, u.email, u.password)
    kirim, tujuan, aktif, sim = halaman_rv(r)
    periksa(kirim and tujuan == "login" and aktif and sim and kode_dari(r, realm) is None
            and k.Page(r.body).form("kc-rs-wa-otp-form") is None,
            f"[{realm}] password benar berhenti di halaman kirim reverse (tantangan aktif, panel simulator local), tanpa isian kode",
            str((kirim, tujuan, aktif, sim)))
    periksa_tanpa_token(realm, r, "halaman kirim", u.nomor)

    # Kiriman tanpa token dan pemeriksaan sebelum pesan masuk: tetap menunggu, tanpa kode otorisasi.
    r = simulasi_rv(b, r, u.nomor, "halo, ini bukan kode")
    periksa(halaman_rv(r)[2] and kode_dari(r, realm) is None and "belum kami terima" in teks_halaman(r),
            f"[{realm}] pesan tanpa token: tantangan tetap menunggu, info belum diterima")
    r = kirim_rv(b, r, {})
    periksa(halaman_rv(r)[2] and kode_dari(r, realm) is None,
            f"[{realm}] pemeriksaan otomatis (kiriman tanpa tombol) sebelum pesan masuk: tetap menunggu")

    # Pengirim salah: tantangan ditutup, gagal dihitung, pesan seragam.
    bf0 = gagal_bf(realm, u.id)
    r = simulasi_rv(b, r, lain)
    periksa(kode_dari(r, realm) is None and halaman_rv(r)[0] and not halaman_rv(r)[2] and not halaman_rv(r)[3],
            f"[{realm}] pesan dari nomor lain: tanpa kode otorisasi, tantangan tertutup, panel simulator hilang")
    galat_seragam(realm, r, "pengirim salah", u.nomor)
    tombol_utama_kode_baru(realm, r, "pengirim salah")
    periksa(gagal_bf(realm, u.id) == bf0 + 1, f"[{realm}] pengirim salah dihitung deteksi brute force (+1)",
            f"{bf0} -> {gagal_bf(realm, u.id)}")
    periksa("invalid_user_credentials" in galat_event(realm, u.id), f"[{realm}] pengirim salah tercatat LOGIN_ERROR invalid_user_credentials")

    # Dipakai ulang: "Saya sudah mengirim" dan kiriman dari nomor benar sesudah tertutup tidak meloloskan apa pun.
    f = k.Page(r.body).form("kc-rs-wa-kirim-form")
    time.sleep(JEDA)
    r = ikuti(b, b.open(f["action"], {"login": "1"}))
    periksa(kode_dari(r, realm) is None and not halaman_rv(r)[2], f"[{realm}] tantangan tertutup: periksa ulang tanpa kode otorisasi")
    time.sleep(JEDA)
    r2 = ikuti(b, b.open(f["action"], {"simulate": "1", "sim_sender": u.nomor, "sim_text": ""}))
    periksa(kode_dari(r2, realm) is None, f"[{realm}] tantangan tertutup: simulasi dari nomor benar tanpa tantangan aktif tidak meloloskan")
    r = r2

    # Buat kode baru: jeda 30 detik, lalu tantangan baru.
    r = kirim_rv(b, r, {"restart": "1"})
    periksa("dibuat lagi dalam" in teks_halaman(r) and not halaman_rv(r)[2], f"[{realm}] buat kode baru dalam jeda 30 detik ditolak dengan info jeda")
    time.sleep(JEDA_KODE_BARU)
    r = kirim_rv(b, r, {"restart": "1"})
    periksa(halaman_rv(r)[2] and halaman_rv(r)[3], f"[{realm}] buat kode baru sesudah jeda: tantangan aktif lagi")
    periksa_tanpa_token(realm, r, "kode baru", u.nomor)

    # Sesi lain akun yang sama menggantikan tantangan: pesan benar untuk sesi pertama tidak lagi meloloskan.
    b2, verifier2, r_b = mulai(realm)
    r_b = kirim_password(b2, r_b, u.email, u.password)
    periksa(halaman_rv(r_b)[2], f"[{realm}] sesi kedua: tantangan reverse baru")
    r = simulasi_rv(b, r, u.nomor)
    periksa(kode_dari(r, realm) is None and not halaman_rv(r)[2], f"[{realm}] sesi pertama sesudah diganti sesi lain: pesan benar tidak meloloskan")
    galat_seragam(realm, r, "diganti sesi lain", u.nomor)

    # Sesi kedua: pesan dari nomor terdaftar meloloskan login; amr wa_otp; kiriman ulang tidak menerbitkan kode.
    f_sim = k.Page(r_b.body).form("kc-rs-wa-simulator")
    data = {"simulate": "1", "sim_sender": u.nomor, "sim_text": ""}
    time.sleep(JEDA)
    r_b = ikuti(b2, b2.open(f_sim["action"], data))
    code = kode_dari(r_b, realm)
    periksa(code is not None, f"[{realm}] pesan dari nomor terdaftar (sama persis) meloloskan login: kode otorisasi terbit")
    if code is not None:
        t = tukar_kode(realm, code, verifier2)
        amr = klaim(t.json()["access_token"]).get("amr") if t.status == 200 else None
        periksa(amr == ["pwd", "wa_otp"], f"[{realm}] token reverse memuat amr [pwd, wa_otp] (faktor tetap wa_otp)", str(amr))
    time.sleep(JEDA)
    r_ulang = ikuti(b2, b2.open(f_sim["action"], data))
    periksa(kode_dari(r_ulang, realm) is None, f"[{realm}] kiriman ulang formulir yang sama sesudah sukses tidak menerbitkan kode otorisasi")
    # Nomor ditulis dalam bentuk lokal (08...) oleh simulator tetap nomor yang sama sesudah normalisasi.
    b3, verifier3, r3 = mulai(realm)
    r3 = kirim_password(b3, r3, u.email, u.password)
    r3 = simulasi_rv(b3, r3, "0" + u.nomor[3:])
    periksa(kode_dari(r3, realm) is not None, f"[{realm}] nomor pengirim bentuk lokal 08... dinormalkan ke +62 yang sama: lolos")


def cek_wa_reverse_enroll(realm):
    """Pendaftaran nomor rs-wa-enroll mode reverse (TD-771): nomor dibuktikan dengan pesan DARI nomor itu; pengirim lain
    ditolak dan dihitung; nomor tidak terikat sebelum pesan yang benar; sesudahnya login reverse dengan nomor itu."""
    print(f"== [{realm}] reverse OTP: pendaftaran nomor rs-wa-enroll (ADR-037 butir 2, TD-771)")
    u = UserUji(realm, "rve")
    nomor = nomor_uji()
    lain = nomor_uji()
    while lain == nomor:
        lain = nomor_uji()
    _, link = tautan_aksi(realm, u.id, ["UPDATE_PASSWORD", ENROLL])
    if not periksa(link is not None, f"[{realm}] tautan aktivasi (UPDATE_PASSWORD + rs-wa-enroll) terkirim"):
        return
    u.password = "Uji-" + secrets.token_urlsafe(12)
    b = k.Browser(BASE)
    r = buka_tautan(b, link, u.password)
    periksa(langkah_enroll(r) == "input" and "Lanjut ke verifikasi WhatsApp" in teks_halaman(r) and "Kirim kode" not in teks_halaman(r),
            f"[{realm}] langkah nomor mode reverse: tombol lanjut ke verifikasi WhatsApp, tanpa janji kode dikirim", str(langkah_enroll(r)))
    r = kirim_enroll(b, r, {"send": "1", "phone": nomor})
    kirim, tujuan, aktif, sim = halaman_rv(r)
    periksa(kirim and tujuan == "enroll" and aktif and sim and 'id="kc-rs-wa-edit"' in r.body,
            f"[{realm}] sesudah nomor diketik: halaman kirim tujuan enroll (aktif, simulator, tombol Ubah nomor)", str((kirim, tujuan, aktif, sim)))
    periksa_tanpa_token(realm, r, "kirim enroll", nomor)
    a = {n: v[0] for n, v in (ADMIN.get(f"{realm}/users/{u.id}").get("attributes") or {}).items() if v}
    periksa(a.get("rs_wa_phone_pending") == nomor and "rs_wa_phone" not in a,
            f"[{realm}] nomor diketik tersimpan sebagai pending, belum faktor")

    bf0 = gagal_bf(realm, u.id)
    r = simulasi_rv(b, r, lain)
    a = {n: v[0] for n, v in (ADMIN.get(f"{realm}/users/{u.id}").get("attributes") or {}).items() if v}
    periksa("rs_wa_phone" not in a and not halaman_rv(r)[2], f"[{realm}] enroll: pesan dari nomor lain tidak mengikat, tantangan tertutup")
    galat_seragam(realm, r, "enroll pengirim salah", nomor)
    tombol_utama_kode_baru(realm, r, "enroll pengirim salah")
    periksa(gagal_bf(realm, u.id) == bf0 + 1, f"[{realm}] enroll: pengirim salah dihitung brute force (+1)")

    time.sleep(JEDA_KODE_BARU)
    r = kirim_rv(b, r, {"restart": "1"})
    periksa(halaman_rv(r)[2] and halaman_rv(r)[1] == "enroll", f"[{realm}] enroll: buat kode baru untuk nomor pending sesudah jeda")
    sebelum = daftar_email()
    r = simulasi_rv(b, r, nomor)
    periksa(langkah_enroll(r) == "offer" or kode_dari(r, realm) is not None or k.Page(r.body).form("kc-rs-wa-kirim-form") is None,
            f"[{realm}] enroll: pesan dari nomor yang didaftarkan menyelesaikan verifikasi", str(langkah_enroll(r)))
    a = {n: v[0] for n, v in (ADMIN.get(f"{realm}/users/{u.id}").get("attributes") or {}).items() if v}
    periksa(a.get("rs_wa_phone") == nomor and "rs_wa_phone_pending" not in a,
            f"[{realm}] enroll: rs_wa_phone = nomor yang mengirim pesan; pending dihapus")
    _, raw = baca_email(sebelum)
    isi = teks_email(raw)[1] if raw is not None else ""
    periksa(raw is not None and nomor not in isi and nomor[3:] not in isi and nomor[-4:] in isi,
            f"[{realm}] enroll: email pemberitahuan terkirim dengan empat digit terakhir saja")
    if langkah_enroll(r) == "offer":
        selesaikan_tawaran_kode(b, r, realm, u)

    # Login reverse sesudahnya dengan nomor itu.
    b2, verifier, r2 = mulai(realm)
    r2 = kirim_password(b2, r2, u.email, u.password)
    periksa(halaman_rv(r2)[1] == "login", f"[{realm}] login sesudah enroll reverse: halaman kirim tujuan login")
    r2 = simulasi_rv(b2, r2, nomor)
    periksa(kode_dari(r2, realm) is not None, f"[{realm}] login reverse dengan nomor yang baru didaftarkan berhasil")


def main_reverse():
    """KC_CHECK_WA_MODE=reverse: skenario reverse OTP realm korporat dan pasien saja (TD-772)."""
    try:
        for realm in ("korporat", "pasien"):
            r = k.request("GET", f"{BASE}/realms/{realm}")
            if not periksa(r.status == 200, f"[{realm}] realm ada"):
                continue
            jalankan(f"[{realm}] reverse login", cek_wa_reverse_login, realm)
            jalankan(f"[{realm}] reverse enroll", cek_wa_reverse_enroll, realm)
            jalankan(f"[{realm}] direct grant ditolak (reverse)", cek_direct_grant_wa, realm)
    finally:
        for realm, uid in USER_UJI:
            ADMIN.call("DELETE", f"{realm}/users/{uid}")
    print(f"keycloak-check (reverse): {LULUS} lulus, {GAGAL} gagal")
    if LULUS < MIN_LULUS:
        print(f"keycloak-check: jumlah lulus {LULUS} di bawah batas bawah mode ini ({MIN_LULUS}); ada skenario yang tidak berjalan",
              file=sys.stderr)
        return 1
    return 0 if GAGAL == 0 and LULUS > 0 else 1


def realm_json(realm):
    with open(os.path.join(RAIZ, "infra", "keycloak", "realms", f"{realm}.json"), encoding="utf-8") as fh:
        return json.load(fh)


# Pohon alur realm-as-code dan Keycloak hidup: satu definisi bersama penjaga penerapan pasca-impor (F1 b review TD-204).
pohon_json = penjaga_deploy.pohon_json


def pohon_live(realm, alias):
    return penjaga_deploy.pohon_live(ADMIN.get, realm, alias)


def cek_alur_wa(realm):
    """A32-T6 (ADR-032 butir 2, KEPUTUSAN-836-850): alur, aksi wajib, kebijakan, dan atribut realm kode WhatsApp (korporat, pasien) di Keycloak
    hidup sama persis dengan <realm>.json (drift R4: keycloak-config-cli tidak menghapus objek tambahan)."""
    rj = realm_json(realm)
    d = ADMIN.get(realm)
    for kunci in ALUR_TERIKAT:
        alias = rj[kunci]
        harap, ada = pohon_json(rj, alias), pohon_live(realm, alias)
        rincian = "" if harap == ada else "\n".join(
            difflib.unified_diff([repr(x) for x in harap], [repr(x) for x in ada], f"{realm}.json", "Keycloak", lineterm="", n=0))
        periksa(d.get(kunci) == alias and harap == ada,
                f"[{realm}] drift alur {kunci} ({alias}): eksekusi, requirement, urutan, dan konfigurasi sama dengan {realm}.json", rincian[:1500])
    puncak = sorted(f["alias"] for f in ADMIN.get(f"{realm}/authentication/flows") if not f.get("builtIn"))
    harap_puncak = sorted(f["alias"] for f in rj["authenticationFlows"] if f["topLevel"])
    periksa(puncak == harap_puncak, f"[{realm}] tidak ada alur puncak sisa atau tambahan (rs-browser-forms, rs-reset-2fa, ...)",
            f"Keycloak={puncak} json={harap_puncak}")
    prov = {x["id"] for x in ADMIN.get(f"{realm}/authentication/authenticator-providers")}
    periksa(set(penjaga_deploy.FACTORY_WA) <= prov,
            f"[{realm}] provider rs-wa-gate, rs-wa-otp-form, rs-wa-account-guard, dan rs-wa-default-2fa termuat di image Keycloak")
    ra = {a["alias"]: a for a in ADMIN.get(f"{realm}/authentication/required-actions")}
    p_ = {a: ra.get(a, {}).get("priority", -1) for a in ("VERIFY_EMAIL", "UPDATE_PASSWORD", ENROLL, "CONFIGURE_RECOVERY_AUTHN_CODES")}
    periksa(ra.get("CONFIGURE_TOTP", {}).get("enabled") is False and ra.get(ENROLL, {}).get("enabled") is True
            and all(ra.get(a, {}).get("enabled") is True for a in p_)
            and p_["VERIFY_EMAIL"] < p_["UPDATE_PASSWORD"] < p_[ENROLL] < p_["CONFIGURE_RECOVERY_AUTHN_CODES"],
            f"[{realm}] aksi wajib: Configure OTP mati; Verify Email < Update Password < rs-wa-enroll < kode pemulihan", str(p_))
    rc = ADMIN.call("GET", f"{realm}/authentication/required-actions/CONFIGURE_RECOVERY_AUTHN_CODES/config")
    rc_cfg = (rc.json() or {}).get("config") if rc.status == 200 else None
    print(f"  INFO [{realm}] butir verifikasi 1: konfigurasi aksi kode pemulihan dari impor realm: HTTP {rc.status} {rc_cfg}")
    periksa(rc_cfg == {"max_auth_age": "0", "warning_threshold": "4"},
            f"[{realm}] konfigurasi aksi kode pemulihan dari realm-as-code tersimpan (max_auth_age=0, R6)", str(rc_cfg))
    pol = d.get("passwordPolicy") or ""
    periksa("maxAuthAge(0)" in pol and "forceExpiredPasswordChange" not in pol,
            f"[{realm}] kebijakan password: maxAuthAge(0), tanpa kedaluwarsa password (R6, TD-182)", pol)
    periksa(d.get("webAuthnPolicyPasswordlessPasskeysEnabled") in (None, False) and d.get("maxTemporaryLockouts") == 0,
            f"[{realm}] passkeys mati dan maxTemporaryLockouts 0 (KEPUTUSAN-796, TD-157)")
    up = ADMIN.get(f"{realm}/users/profile")
    at = {a["name"]: a for a in up.get("attributes", [])}
    harap_at = {"rs_wa_phone": ["admin"], "rs_wa_phone_pending": ["admin"], "rs_wa_reset_pending": ["admin"], "rs_wa_recovery_bound_at": []}
    periksa(all((at.get(n) or {}).get("permissions") == {"view": ["admin"], "edit": e} and not (at.get(n) or {}).get("required")
                for n, e in harap_at.items()) and not up.get("unmanagedAttributePolicy"),
            f"[{realm}] user profile: empat atribut rs_wa_* hanya admin, tanpa wajib isi; atribut tak terkelola tidak diizinkan",
            str({n: (at.get(n) or {}).get("permissions") for n in harap_at}))
    klien = {c["clientId"]: c for c in ADMIN.get(f"{realm}/clients")}
    amr = [m for m in (klien.get(KLIEN[realm]["client_id"], {}).get("protocolMappers") or []) if m.get("protocolMapper") == "oidc-amr-mapper"]
    periksa(len(amr) == 1 and (amr[0].get("config") or {}).get("access.token.claim") == "true"
            and (amr[0].get("config") or {}).get("id.token.claim") == "false",
            f"[{realm}] klien BFF: satu mapper amr, hanya access token")
    # Review keamanan A32-T6 T5 (TD-202): klien hidup sama dengan penjaga statis realm-korporat-mfa.test.ts (TD-192 K2):
    # tanpa override alur (melewati rs-browser-mfa), device, CIBA, atau token exchange; tidak ditulis = mati.
    def _klien_longgar(c):
        at = c.get("attributes") or {}
        return [x for x, aktif in (("override alur", bool(c.get("authenticationFlowBindingOverrides"))),
                                   ("device", at.get("oauth2.device.authorization.grant.enabled", "false") != "false"),
                                   ("CIBA", at.get("oidc.ciba.grant.enabled", "false") != "false"),
                                   ("token exchange", at.get("standard.token.exchange.enabled", "false") != "false")) if aktif]
    longgar = {cid: _klien_longgar(c) for cid, c in klien.items() if _klien_longgar(c)}
    periksa(not longgar, f"[{realm}] semua klien hidup ({len(klien)}): override alur kosong, device, CIBA, dan token exchange mati (T5, TD-202)",
            str(longgar))
    with open(os.path.join(RAIZ, "apps", "rs-backend", "src", "modules", "identity", "idp_domain.rs"), encoding="utf-8") as fh:
        m = re.search(r"pub const HR_ACTIVATION_ACTIONS: &\[&str\] = &\[([^\]]*)\];", fh.read())
    backend = re.findall(r'"([^"]+)"', m.group(1)) if m else None
    periksa(backend == AKSI_AKTIVASI_HR and all(ra.get(a, {}).get("enabled") is True for a in AKSI_AKTIVASI_HR),
            f"[{realm}] aksi aktivasi HR backend (HR_ACTIVATION_ACTIONS) = {AKSI_AKTIVASI_HR}, semuanya aktif di realm", str(backend))


def cek_amr_dan_autentikasi_ulang(realm):
    """A32-T6 skenario 9 (amr pada login, refresh, dan SSO) dan R5.2 (prompt=login, max_age=0: password saja tanpa
    code=; sesudah kode benar amr memuat wa_otp dengan auth_time baru). User sendiri: batas relay 5 kirim per akun."""
    print(f"== [{realm}] amr pwd + wa_otp dan autentikasi ulang (A32-T6 skenario 9, R5.2)")
    u = user_wa(realm, "amr")
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, u.email, u.password)
    r = kirim_f2(realm, b, r, OTP_KODE)
    code = kode_dari(r, realm)
    t = tukar_kode(realm, code, verifier) if code else None
    if not periksa(t is not None and t.status == 200, f"[{realm}] login password + kode WhatsApp menerbitkan token"):
        return
    a1 = klaim(t.json()["access_token"])
    periksa(a1.get("amr") == ["pwd", "wa_otp"], f"[{realm}] amr token login = [pwd, wa_otp]", str(a1.get("amr")))
    rr = segarkan(realm, t.json()["refresh_token"])
    periksa(rr.status == 200 and klaim(rr.json()["access_token"]).get("amr") == ["pwd", "wa_otp"],
            f"[{realm}] amr tetap [pwd, wa_otp] sesudah refresh token (maxAge referensi = sesi SSO terpanjang)", f"HTTP {rr.status}")
    b, v2, r = mulai(realm, browser=b)
    c2 = kode_dari(r, realm)
    t2 = tukar_kode(realm, c2, v2) if c2 else None
    periksa(t2 is not None and t2.status == 200 and klaim(t2.json()["access_token"]).get("amr") == ["pwd", "wa_otp"],
            f"[{realm}] amr tetap [pwd, wa_otp] pada login SSO (cookie)")
    terakhir = {}  # klaim token login lengkap terakhir (iterasi max_age=0), acuan auth_time pemeriksaan TD-274
    for nama, ekstra in (("prompt=login", {"prompt": "login"}), ("max_age=0", {"max_age": "0"})):
        time.sleep(1.1)
        b, v3, r = mulai(realm, browser=b, ekstra=ekstra)
        r = ikuti(b, r)
        f = k.Page(r.body).form("kc-form-login")
        if not periksa(f is not None and kode_dari(r, realm) is None, f"[{realm}] {nama}: cookie tidak cukup, formulir password diminta"):
            continue
        r = kirim_password_ulang(b, r, u.password)
        periksa(kode_dari(r, realm) is None and k.Page(r.body).form("kc-rs-wa-otp-form") is not None,
                f"[{realm}] {nama}: password saja tidak menerbitkan code=, halaman kode WhatsApp")
        r = kirim_f2(realm, b, r, OTP_KODE)
        c3 = kode_dari(r, realm)
        t3 = tukar_kode(realm, c3, v3) if c3 else None
        a3 = klaim(t3.json()["access_token"]) if t3 is not None and t3.status == 200 else {}
        periksa(a3.get("amr") == ["pwd", "wa_otp"] and a3.get("auth_time", 0) > a1.get("auth_time", 0),
                f"[{realm}] {nama}: sesudah kode benar amr [pwd, wa_otp] dengan auth_time baru", f"{a3.get('amr')} {a3.get('auth_time')}")
        if nama == "max_age=0":
            terakhir = a3
    acuan = terakhir.get("auth_time", 0)
    if not periksa(acuan > 0, f"[{realm}] acuan auth_time login ulang max_age=0 lengkap tersedia (TD-274)"):
        return

    def sso_tetap(keadaan):
        # Review keamanan P7 B-1: J1 hanya bergantung pada auth_time. Sesudah login ulang ditinggal atau gagal, otorisasi
        # BARU di peramban yang sama TANPA max_age (cookie SSO) harus membawa auth_time login lengkap terakhir, tidak lebih
        # baru, dan amr tetap [pwd, wa_otp]; bila lebih baru, langkah yang tidak selesai terhitung sebagai autentikasi.
        _, v, rs = mulai(realm, browser=b)
        rs = ikuti(b, rs)
        cs = kode_dari(rs, realm)
        ts = tukar_kode(realm, cs, v) if cs else None
        a = klaim(ts.json()["access_token"]) if ts is not None and ts.status == 200 else {}
        at = a.get("auth_time", 0)
        periksa(a.get("amr") == ["pwd", "wa_otp"] and at == acuan,
                f"[{realm}] {keadaan}, lalu otorisasi baru tanpa max_age (SSO): auth_time = login lengkap terakhir, amr [pwd, wa_otp] (TD-274, B-1)",
                f"amr={a.get('amr')} auth_time={'sama' if at == acuan else ('lebih baru' if at > acuan else ('tidak ada token' if not a else 'lebih lama'))}")

    # Ditinggal di formulir password (tanpa kiriman relay).
    time.sleep(1.1)
    b, _, r = mulai(realm, browser=b, ekstra={"max_age": "0"})
    r = ikuti(b, r)
    periksa(k.Page(r.body).form("kc-form-login") is not None and kode_dari(r, realm) is None,
            f"[{realm}] max_age=0 ditinggal di formulir password: tanpa code= (TD-274, B-1)")
    sso_tetap("login ulang max_age=0 ditinggal di formulir password")
    # Ditinggal di halaman kode WhatsApp sesudah password benar (kiriman relay ke-4 untuk user ini, batas 5).
    time.sleep(1.1)
    b, _, r = mulai(realm, browser=b, ekstra={"max_age": "0"})
    r = ikuti(b, r)
    r = kirim_password_ulang(b, r, u.password)
    periksa(kode_dari(r, realm) is None and k.Page(r.body).form("kc-rs-wa-otp-form") is not None,
            f"[{realm}] max_age=0 ditinggal di halaman kode WhatsApp sesudah password benar: tanpa code= (TD-274, B-1)")
    sso_tetap("login ulang max_age=0 ditinggal di halaman kode WhatsApp")
    # TD-274 butir 1 (gerbang P7b A32-T15, KEPUTUSAN-1043/1085), negatif: login ulang max_age=0 dengan sesi SSO aktif
    # (cookie `b` dari login di atas), password benar lalu kode WhatsApp SALAH: tidak ada code= sehingga tidak ada token,
    # dan halaman kode WhatsApp tetap ditampilkan. Kiriman relay ke-5 untuk user ini (batas 5).
    time.sleep(1.1)
    b, v4, r = mulai(realm, browser=b, ekstra={"max_age": "0"})
    r = ikuti(b, r)
    if not periksa(k.Page(r.body).form("kc-form-login") is not None and kode_dari(r, realm) is None,
                   f"[{realm}] max_age=0 dengan sesi SSO aktif: cookie tidak cukup, formulir password diminta (TD-274)"):
        return
    r = kirim_password_ulang(b, r, u.password)
    r = kirim_f2(realm, b, r, kode_f2_salah(realm, u))
    c4 = kode_dari(r, realm)
    t4 = tukar_kode(realm, c4, v4) if c4 else None
    periksa(c4 is None and t4 is None and k.Page(r.body).form("kc-rs-wa-otp-form") is not None,
            f"[{realm}] max_age=0: kode WhatsApp salah tidak menerbitkan code= maupun token, halaman kode tetap (TD-274)",
            f"code={'ada' if c4 else 'tidak ada'} token={'HTTP ' + str(t4.status) if t4 is not None else 'tidak ada'}")
    sso_tetap("login ulang max_age=0 dengan kode WhatsApp salah")


def cek_verifikasi_email_dulu_wa(realm):
    """Pendamping cek_verifikasi_email_dulu untuk korporat: gerbang dan kode WhatsApp berjalan sebelum aksi wajib, jadi
    Verify Email muncul sesudah faktor kedua; tidak ada kredensial OTP dan tidak ada kode otorisasi sebelum verifikasi."""
    print(f"== [{realm}] verifikasi email sesudah faktor kedua WhatsApp, sebelum kode otorisasi (A32-T6)")
    u = user_wa(realm, "belumverif", email_terverifikasi=False)
    asli = smtp_ke_penangkap(realm)
    try:
        b, _, r = mulai(realm)
        r = kirim_password(b, r, u.email, u.password)
        periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and kode_dari(r, realm) is None,
                f"[{realm}] email belum terverifikasi: password benar menuju kode WhatsApp, tanpa kode otorisasi")
        r = kirim_f2(realm, b, r, OTP_KODE)
        periksa("template: login-verify-email.ftl" in r.body and kode_dari(r, realm) is None,
                f"[{realm}] sesudah kode WhatsApp: halaman verifikasi email, tanpa kode otorisasi")
        creds = [c["type"] for c in ADMIN.get(f"{realm}/users/{u.id}/credentials")]
        periksa("otp" not in creds, f"[{realm}] tidak ada kredensial OTP", str(creds))
    finally:
        pulihkan_smtp(realm, asli)


def cek_halaman_wa_tema(realm):
    """Tema halaman kode WhatsApp korporat: berbahasa Indonesia, tanpa domain luar, pesan kode salah, tautan kode pemulihan."""
    print(f"== [{realm}] tema: halaman kode WhatsApp (A32-T6)")
    u = user_wa(realm, "tema")
    b, _, r = mulai(realm)
    r = kirim_password(b, r, u.email, u.password)
    periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and 'lang="id"' in r.body and "Masukkan kode dari WhatsApp" in k.unescape(r.body),
            f"[{realm}] halaman kode WhatsApp bertema dan berbahasa Indonesia")
    periksa(not url_luar(r.body), f"[{realm}] halaman kode WhatsApp tanpa URL ke domain luar", "; ".join(url_luar(r.body)[:5]))
    periksa(k.Page(r.body).form("kc-select-try-another-way-form") is None,
            f"[{realm}] tanpa kode pemulihan tersimpan: halaman kode WhatsApp tanpa tautan 'cara lain'")
    if realm == "korporat":
        cek_kode_kotak(realm, r.body, galat=False, nama="halaman kode WhatsApp")
    r = kirim_f2(realm, b, r, kode_f2_salah(realm, u))
    periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and "Kode tidak sesuai atau sudah tidak berlaku" in k.unescape(r.body),
            f"[{realm}] kode WhatsApp salah: pesan berbahasa Indonesia")
    if realm == "korporat":
        cek_kode_kotak(realm, r.body, galat=True, nama="halaman kode WhatsApp, kode salah")


def panjang_kode_tema():
    """Properti rsKodePanjang tema login korporat (jumlah kotak isian kode WhatsApp)."""
    with open(os.path.join(RAIZ, "infra", "keycloak", "themes", "ruang-sehat-korporat", "login", "theme.properties"), encoding="utf-8") as fh:
        nilai = [b.split("=", 1)[1].strip() for b in fh if b.startswith("rsKodePanjang=")]
    return int(nilai[0]) if len(nilai) == 1 else None


def cek_kode_kotak(realm, body, galat, nama):
    """Isian kode berkotak tema korporat (owner 2026-12-08): satu isian otp sungguhan (kontrak provider tetap), kotak
    dekoratif aria-hidden sejumlah panjang kode, skrip dari origin Keycloak; galat kode menandai aria-invalid."""
    n = panjang_kode_tema()
    isian = re.findall(r"<input\b[^>]*\bname=\"otp\"[^>]*>", body or "")
    periksa(n == len(OTP_KODE) and len(isian) == 1 and 'id="otp"' in isian[0] and 'autocomplete="one-time-code"' in isian[0]
            and f'maxlength="{n}"' in isian[0] and 'inputmode="text"' in isian[0],
            f"[{realm}] {nama}: satu isian otp (one-time-code, maxlength = panjang kode {n}, sama dengan kode relay)", str(isian)[:300])
    kotak = re.search(r'<div class="rs-kode__kotak" aria-hidden="true">(.*?)</div>', body or "", flags=re.S)
    periksa(kotak is not None and kotak.group(1).count('class="rs-kode__sel"') == n and f'data-rs-kode="{n}"' in body
            and "js/rsKodeKotak.js" in body,
            f"[{realm}] {nama}: {n} kotak aria-hidden dan skrip rsKodeKotak.js dari origin Keycloak")
    if galat:
        periksa(len(isian) == 1 and 'aria-invalid="true"' in isian[0] and 'aria-describedby="kc-rs-wa-feedback"' in isian[0]
                and "rs-kode--galat" in (body or ""),
                f"[{realm}] {nama}: isian ditandai aria-invalid, terhubung ke pesan galat, dan kotak bergaya galat")
    else:
        periksa(not any("aria-invalid" in i for i in isian) and "rs-kode--galat" not in (body or ""),
                f"[{realm}] {nama}: tanpa tanda galat sebelum kode dikirim")


def kredensial(realm, uid):
    return sorted((c["type"], c.get("id"), c.get("createdDate")) for c in ADMIN.get(f"{realm}/users/{uid}/credentials"))


def tautan_aksi(realm, uid, aksi, lifespan=3600):
    """Email execute-actions (Admin REST) lalu tautan token aksinya; (status HTTP, tautan atau None)."""
    sebelum = daftar_email()
    r = ADMIN.call("PUT", f"{realm}/users/{uid}/execute-actions-email?lifespan={lifespan}", aksi)
    if r.status != 204:
        return r.status, None
    _, raw = baca_email(sebelum)
    return r.status, (tautan_atur_ulang(raw) if raw else None)


def buka_tautan(b, link, password_baru=None):
    """Buka tautan token aksi, ikuti konfirmasi, isi ubah password bila diberi; berhenti di halaman lain."""
    r = ikuti(b, b.open(link))
    for _ in range(6):
        p = k.Page(r.body)
        lanjut = [hh for _, hh in p.links if "action-token" in (hh or "")]
        if p.form("kc-passwd-update-form") and password_baru:
            f = p.form("kc-passwd-update-form")
            time.sleep(JEDA)
            r = ikuti(b, b.open(f["action"], dict(f["inputs"], **{"password-new": password_baru, "password-confirm": password_baru})))
            password_baru = None
        elif lanjut and not p.form("kc-rs-wa-enroll-form") and not p.form("kc-passwd-update-form"):
            r = ikuti(b, b.open(html.unescape(lanjut[0])))
        else:
            break
    return r


def minta_atur_ulang(realm, email_, b=None):
    """Lupa password dari halaman login (atau dari peramban `b`); mengembalikan tautan email atau None."""
    sebelum = daftar_email()
    b = b or k.Browser(BASE)
    _, _, r = mulai(realm, browser=b)
    tautan = [h for _, h in k.Page(r.body).links if "reset-credentials" in (h or "")]
    if not tautan:
        return None
    r = ikuti(b, b.open(tautan[0]))
    f = k.Page(r.body).form("kc-reset-password-form")
    if not f:
        return None
    ikuti(b, b.open(f["action"], dict(f["inputs"], username=email_)))
    _, raw = baca_email(sebelum)
    return tautan_atur_ulang(raw) if raw else None


def halaman_penjaga(r, teks):
    """Halaman penolakan rs-wa-account-guard: 403, teks mode, tanpa formulir dan tanpa halaman 400 pembeda."""
    isi = k.unescape(r.body or "")
    return (r.status == 403 and teks in isi and not any(x in (r.body or "") for x in TEKS_SETUP_400)
            and k.Page(r.body).form("kc-form-login") is None and k.Page(r.body).form("kc-passwd-update-form") is None
            and k.Page(r.body).form("kc-rs-wa-otp-form") is None and 'lang="id"' in (r.body or "") and not url_luar(r.body or ""))


def cek_penjaga_akun(realm):
    """A32-T6 skenario 5, 6a, 6b, 7, 8, R5.1, R5.3, R5.4, R5.5 (rancangan revisi 2 §9): penjaga akun rs-wa-account-guard
    (B7, KEPUTUSAN-837) di alur browser dan atur ulang, kontrol R1 rs-wa-enroll di jalur token aksi (KEPUTUSAN-841)."""
    print(f"== [{realm}] penjaga akun dan kontrol R1 (A32-T6: TD-178, TD-182, TD-192 K1)")
    nomor_dipakai = []
    asli = smtp_ke_penangkap(realm)
    try:
        # 5 dan R5.1: sesi SSO, lalu nomor dihapus admin atau pemulihan diset (tanpa logout).
        for nama, ubah in (("tanpa nomor", {"rs_wa_phone": None}), ("pemulihan menunggu", {"rs_wa_reset_pending": NIAT_PULIH})):
            u = user_wa(realm, "p5")
            nomor_dipakai.append(u.nomor)
            b, verifier, r = mulai(realm)
            r = kirim_password(b, r, u.email, u.password)
            r = kirim_f2(realm, b, r, OTP_KODE)
            if not periksa(kode_dari(r, realm) is not None, f"[{realm}] penjaga '{nama}': login pertama berhasil (sesi SSO)"):
                continue
            periksa(atur_atribut(realm, u.id, **ubah), f"[{realm}] penjaga '{nama}': atribut diubah admin, sesi SSO tetap")
            for ket, ekstra in (("cookie", None), ("cookie + kc_action=rs-wa-enroll", {"kc_action": ENROLL})):
                _, _, r = mulai(realm, browser=b, ekstra=ekstra)
                r = ikuti(b, r)
                # Dua asersi terpisah (review kode A32-T6 F5): run B memperlihatkan apakah code= bocor tanpa penjaga.
                periksa(kode_dari(r, realm) is None, f"[{realm}] penjaga '{nama}', {ket}: tanpa code= (TD-178 i)", f"HTTP {r.status}")
                periksa(halaman_penjaga(r, TEKS_PENJAGA_SESI), f"[{realm}] penjaga '{nama}', {ket}: halaman penjaga (403)", f"HTTP {r.status}")
            _, _, r = mulai(realm, browser=b, ekstra={"prompt": "none"})
            r = ikuti(b, r)
            q = urllib.parse.parse_qs(urllib.parse.urlsplit(r.location or "").query)
            print(f"  INFO [{realm}] R5.1 prompt=none '{nama}': HTTP {r.status} error={q.get('error')}")
            periksa(kode_dari(r, realm) is None and "code" not in q, f"[{realm}] R5.1 prompt=none '{nama}': tanpa code=", f"HTTP {r.status} {q.get('error')}")
            time.sleep(1)
            periksa(percobaan_gagal(realm, u.id).get("numFailures", 0) == 0,
                    f"[{realm}] penjaga '{nama}': penolakan tidak dihitung brute force (kategori rs-wa-guard, KEPUTUSAN-838)")
            ev = [e for e in (ADMIN.get(f"{realm}/events?user={u.id}&type=LOGIN_ERROR&max=20") or []) if "rs_wa_guard" in (e.get("details") or {})]
            alasan = "not_enrolled" if nama == "tanpa nomor" else "reset_pending"
            periksa(ev and all((e.get("details") or {}).get("rs_wa_guard") == alasan and e.get("error") == "access_denied" for e in ev),
                    f"[{realm}] penjaga '{nama}': event LOGIN_ERROR access_denied rs_wa_guard={alasan}, tanpa nilai atribut",
                    str([(e.get("error"), (e.get("details") or {}).get("rs_wa_guard")) for e in ev][:3]))
            # R5.4: atur ulang dari peramban yang memegang cookie SSO. Keycloak 26.8.2 melewati choose-user (cookie SSO,
            # ResetCredentialChooseUser) dan mengirim email langsung pada GET, jadi daftar email diambil sebelum GET
            # (review keamanan A32-T6 T1). Tautan wajib terkirim dan wajib berakhir di halaman penjaga mode reset.
            if nama == "pemulihan menunggu":
                pw = kredensial(realm, u.id)
                kl = KLIEN[realm]
                sebelum = daftar_email()
                r = ikuti(b, b.open(f"{BASE}/realms/{realm}/login-actions/reset-credentials?client_id={kl['client_id']}"))
                f = k.Page(r.body).form("kc-reset-password-form")
                if f:
                    ikuti(b, b.open(f["action"], dict(f["inputs"], username=u.email)))
                _, raw = baca_email(sebelum)
                link = tautan_atur_ulang(raw) if raw else None
                print(f"  INFO [{realm}] R5.4: choose-user {'dilewati (tanpa formulir)' if not f else 'tampil'}, email {'terkirim' if link else 'tidak terkirim'}")
                if periksa(link is not None, f"[{realm}] R5.4 atur ulang dengan cookie SSO, pemulihan menunggu: email atur ulang terkirim"):
                    r = buka_tautan(b, link)
                    periksa(halaman_penjaga(r, TEKS_PENJAGA_RESET),
                            f"[{realm}] R5.4 atur ulang dengan cookie SSO, pemulihan menunggu: tautan berakhir di halaman penjaga mode reset", f"HTTP {r.status}")
                periksa(kredensial(realm, u.id) == pw and kode_dari(r, realm) is None, f"[{realm}] R5.4: password tetap, tanpa code=")

        # 6a: TD-182 jalur browser. SSO segar, lalu pemulihan + aksi pengguna UPDATE_PASSWORD dan kode pemulihan.
        u = user_wa(realm, "p6a")
        nomor_dipakai.append(u.nomor)
        b, _, r = mulai(realm)
        r = kirim_password(b, r, u.email, u.password)
        r = kirim_f2(realm, b, r, OTP_KODE)
        if periksa(kode_dari(r, realm) is not None, f"[{realm}] 6a: login pertama berhasil (sesi SSO)"):
            atur_atribut(realm, u.id, rs_wa_reset_pending=NIAT_PULIH)
            rep = ADMIN.get(f"{realm}/users/{u.id}")
            ADMIN.call("PUT", f"{realm}/users/{u.id}", dict(rep, requiredActions=["UPDATE_PASSWORD", "CONFIGURE_RECOVERY_AUTHN_CODES"]))
            sebelum = kredensial(realm, u.id)
            hasil = []
            for ekstra in (None, {"kc_action": "UPDATE_PASSWORD"}, {"kc_action": "CONFIGURE_RECOVERY_AUTHN_CODES"}):
                time.sleep(1.1)
                _, _, r = mulai(realm, browser=b, ekstra=ekstra)
                r = ikuti(b, r)
                if k.Page(r.body).form("kc-form-login") is not None:
                    r = kirim_password_ulang(b, r, u.password)
                hasil.append((kode_dari(r, realm), k.Page(r.body).form("kc-passwd-update-form"), k.Page(r.body).form("kc-recovery-codes-settings-form")))
            periksa(all(c is None and f1 is None and f2 is None for c, f1, f2 in hasil) and kredensial(realm, u.id) == sebelum,
                    f"[{realm}] 6a (TD-182 browser): cookie dan kc_action UPDATE_PASSWORD/kode pemulihan tanpa code=, tanpa formulir aksi, kredensial tetap",
                    str([(c is not None, f1 is not None, f2 is not None) for c, f1, f2 in hasil]))

        # 6b: TD-182 jalur token aksi (R1). Pemulihan + aksi pengguna UPDATE_PASSWORD, tautan pemulihan dibuka.
        lama, baru = nomor_uji(), nomor_uji()
        nomor_dipakai += [lama, baru]
        u = user_wa(realm, "p6b", rs_wa_phone=lama, rs_wa_reset_pending=NIAT_PULIH)
        rep = ADMIN.get(f"{realm}/users/{u.id}")
        ADMIN.call("PUT", f"{realm}/users/{u.id}", dict(rep, requiredActions=["UPDATE_PASSWORD"]))
        pw = kredensial(realm, u.id)
        _, link = tautan_aksi(realm, u.id, [ENROLL])
        if periksa(link is not None, f"[{realm}] 6b: tautan pemulihan terkirim"):
            b = k.Browser(BASE)
            r = buka_tautan(b, link)
            periksa(k.Page(r.body).form("kc-passwd-update-form") is None and langkah_enroll(r) == "password",
                    f"[{realm}] 6b (a): formulir ubah password TIDAK tampil; rs-wa-enroll meminta password saat ini", str(langkah_enroll(r)))
            periksa(kredensial(realm, u.id) == pw and "UPDATE_PASSWORD" not in (ADMIN.get(f"{realm}/users/{u.id}").get("requiredActions") or []),
                    f"[{realm}] 6b (b): password lama tetap (createdDate sama), aksi pengguna UPDATE_PASSWORD dibuang")
            if langkah_enroll(r) == "password":
                r = kirim_enroll(b, r, {"password": u.password})
                r = kirim_enroll(b, r, {"send": "1", "phone": baru})
                r = kirim_enroll(b, r, {"otp": OTP_KODE})
                a = {n: v[0] for n, v in (ADMIN.get(f"{realm}/users/{u.id}").get("attributes") or {}).items() if v}
                periksa(a.get("rs_wa_phone") == baru and "rs_wa_reset_pending" not in a and kredensial(realm, u.id) == pw,
                        f"[{realm}] 6b (c): password lama + kode ke nomor baru: nomor terikat, pemulihan selesai, password tetap")
            ev = ADMIN.get(f"{realm}/events?user={u.id}&max=50") or []
            periksa(any((e.get("details") or {}).get("rs_wa_enroll") == "user_actions_dropped" for e in ev),
                    f"[{realm}] 6b: event rs_wa_enroll=user_actions_dropped tercatat (KEPUTUSAN-841)")
        # 6b varian kode pemulihan: tidak ada kredensial kode pemulihan baru sebelum nomor terikat.
        u = user_wa(realm, "p6b-rc", rs_wa_reset_pending=NIAT_PULIH)
        nomor_dipakai.append(u.nomor)
        rep = ADMIN.get(f"{realm}/users/{u.id}")
        ADMIN.call("PUT", f"{realm}/users/{u.id}", dict(rep, requiredActions=["CONFIGURE_RECOVERY_AUTHN_CODES"]))
        _, link = tautan_aksi(realm, u.id, [ENROLL])
        if link:
            r = buka_tautan(k.Browser(BASE), link)
            periksa(k.Page(r.body).form("kc-recovery-codes-settings-form") is None and langkah_enroll(r) == "password"
                    and "recovery-authn-codes" not in [c[0] for c in kredensial(realm, u.id)],
                    f"[{realm}] 6b varian kode pemulihan: halaman kode pemulihan tidak tampil sebelum nomor terikat", str(langkah_enroll(r)))
        # 6b varian BLOCKED: tautan aktivasi lama ke akun pemulihan + aksi pengguna UPDATE_PASSWORD.
        u = user_wa(realm, "p6b-blk", rs_wa_reset_pending=NIAT_PULIH)
        nomor_dipakai.append(u.nomor)
        rep = ADMIN.get(f"{realm}/users/{u.id}")
        ADMIN.call("PUT", f"{realm}/users/{u.id}", dict(rep, requiredActions=["UPDATE_PASSWORD"]))
        pw = kredensial(realm, u.id)
        _, link = tautan_aksi(realm, u.id, AKSI_AKTIVASI_HR)
        if link:
            r = buka_tautan(k.Browser(BASE), link, "Ganti-" + secrets.token_urlsafe(12))
            a = {n: v[0] for n, v in (ADMIN.get(f"{realm}/users/{u.id}").get("attributes") or {}).items() if v}
            periksa(TEKS_ENROLL_DITOLAK in k.unescape(r.body) and kredensial(realm, u.id) == pw and a.get("rs_wa_phone") == u.nomor
                    and a.get("rs_wa_reset_pending") == NIAT_PULIH,
                    f"[{realm}] 6b varian BLOCKED: password tetap, nomor tidak berubah, pemulihan tetap menunggu")

        # 7: atur ulang per keadaan. Semua penolakan satu halaman (DOM sama), bukan 400.
        halaman = {}
        kasus = [
            ("nomor terverifikasi", {}, True),
            ("hanya nomor pending", {"rs_wa_phone": None, "rs_wa_phone_pending": nomor_uji()}, False),
            ("pemulihan menunggu", {"rs_wa_reset_pending": NIAT_PULIH}, False),
            ("pemulihan kemarin", {"rs_wa_recovery_bound_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - 86400))}, False),
            ("pemulihan di masa depan", {"rs_wa_recovery_bound_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 86400))}, False),
            ("waktu pemulihan rusak", {"rs_wa_recovery_bound_at": "2026-13-45T99:99:99Z"}, False),
            ("pemulihan 8 hari lalu", {"rs_wa_recovery_bound_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - 8 * 86400))}, True),
        ]
        for nama, attr, lolos in kasus:
            u = user_wa(realm, "p7")
            nomor_dipakai.append(u.nomor)
            terikat = attr.pop("rs_wa_recovery_bound_at", None)
            ok = (not attr or atur_atribut(realm, u.id, **attr)) and (terikat is None or atur_atribut_db(realm, u.id, "rs_wa_recovery_bound_at", terikat))
            if (attr or terikat) and not periksa(ok, f"[{realm}] 7 '{nama}': atribut tersimpan"):
                continue
            pw = kredensial(realm, u.id)
            link = minta_atur_ulang(realm, u.email)
            if not periksa(link is not None, f"[{realm}] 7 '{nama}': email atur ulang terkirim (jawaban seragam, N6)"):
                continue
            b2 = k.Browser(BASE)
            r = buka_tautan(b2, link)
            if lolos:
                periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and k.Page(r.body).form("kc-passwd-update-form") is None,
                        f"[{realm}] 7 '{nama}': lolos penjaga, kode WhatsApp (purpose=reset) diminta sebelum password baru")
                r = kirim_f2(realm, b2, r, kode_f2_salah(realm, u))
                periksa(k.Page(r.body).form("kc-passwd-update-form") is None and kredensial(realm, u.id) == pw,
                        f"[{realm}] 7 '{nama}': tanpa kode benar password tidak tersimpan")
            else:
                halaman[nama] = r
                periksa(halaman_penjaga(r, TEKS_PENJAGA_RESET) and kredensial(realm, u.id) == pw,
                        f"[{realm}] 7 '{nama}': halaman penjaga mode reset (403, bukan 400 CREDENTIAL_SETUP_REQUIRED), password tetap",
                        f"HTTP {r.status}")

        # 8: TD-192 K1. Pengguna seperti buatan worker, undangan kedaluwarsa, lalu lupa password.
        surel = f"t31-k1-{secrets.token_hex(4)}@uji.invalid"
        r = ADMIN.call("POST", f"{realm}/users", {"username": surel, "email": surel, "enabled": True, "emailVerified": False,
                                                 "attributes": {"rs_intent_id": [str(uuid.uuid4())]}})
        if periksa(r.status == 201, f"[{realm}] 8: pengguna HR tanpa kredensial dibuat (seperti idp_create_user)"):
            uid = r.location.rsplit("/", 1)[1]
            USER_UJI.append((realm, uid))
            awal_ms = int(time.time() * 1000) - 5000
            st, link_undangan = tautan_aksi(realm, uid, AKSI_AKTIVASI_HR, lifespan=2)
            time.sleep(5)
            link = minta_atur_ulang(realm, surel)
            if periksa(link is not None, f"[{realm}] 8: email atur ulang terkirim untuk akun undangan kedaluwarsa"):
                r = buka_tautan(k.Browser(BASE), link)
                halaman["undangan kedaluwarsa (K1)"] = r
                periksa(halaman_penjaga(r, TEKS_PENJAGA_RESET), f"[{realm}] 8 (K1): halaman penjaga mode reset, bukan 400", f"HTTP {r.status}")
            ev = ADMIN.get(f"{realm}/events?user={uid}&type=LOGIN&dateFrom={awal_ms}&max=20") or []
            periksa(ADMIN.get(f"{realm}/users/{uid}/credentials") == [] and ev == [] and ADMIN.get(f"{realm}/users/{uid}/sessions") == [],
                    f"[{realm}] 8 (K1): tanpa kredensial password, tanpa LOGIN, tanpa sesi (akun tidak teraktivasi)")
        norm = {n: normalisasi(r.body or "") for n, r in halaman.items()}
        periksa(len(set(norm.values())) == 1 and len(norm) >= 5,
                f"[{realm}] 7 dan 8: DOM semua halaman penolakan atur ulang identik ({len(norm)} keadaan)",
                "" if len(set(norm.values())) <= 1 else "\n".join(difflib.unified_diff(
                    list(norm.values())[0].splitlines(), [v for v in norm.values() if v != list(norm.values())[0]][0].splitlines(), lineterm="", n=1))[:1500])

        # R5.3: atur ulang ulang dari dalam sesi token aksi. ResetCredentialChooseUser dan ResetCredentialEmail 26.8.2
        # melewati pilih pengguna dan email bila sesi memuat catatan ACTION_TOKEN_USER_ID ([SRC-1643]); penjaga mode
        # reset harus tetap menolak (review keamanan A32-T6 T2). Jalur yang terjangkau: sesi tautan atur ulang (aksi
        # AUTHENTICATE, alur reset) yang sedang menampilkan halaman penjaga, lalu reset-credentials dengan tab_id sama.
        u = UserUji(realm, "r53", email_terverifikasi=False)
        pw = kredensial(realm, u.id)
        b = k.Browser(BASE)
        link = minta_atur_ulang(realm, u.email, b=b)
        if periksa(link is not None, f"[{realm}] R5.3: email atur ulang terkirim untuk akun tanpa nomor"):
            r = buka_tautan(b, link)
            periksa(halaman_penjaga(r, TEKS_PENJAGA_RESET), f"[{realm}] R5.3: tautan atur ulang berakhir di halaman penjaga mode reset", f"HTTP {r.status}")
            q = urllib.parse.parse_qs(urllib.parse.urlsplit(html.unescape(link)).query)
            if periksa(q.get("tab_id") and q.get("client_id"), f"[{realm}] R5.3: tautan memuat client_id dan tab_id sesi atur ulang"):
                sebelum = daftar_email()
                r = ikuti(b, b.open(f"{BASE}/realms/{realm}/login-actions/reset-credentials?"
                                    + urllib.parse.urlencode({"client_id": q["client_id"][0], "tab_id": q["tab_id"][0]})))
                time.sleep(2)
                surat_baru = [x for x in daftar_email() if x not in sebelum]
                print(f"  INFO [{realm}] R5.3: atur ulang ulang dari sesi token atur ulang: HTTP {r.status}, "
                      f"penjaga={halaman_penjaga(r, TEKS_PENJAGA_RESET)}, formulir={[f_['id'] for f_ in k.Page(r.body).forms]}, email baru={len(surat_baru)}")
                periksa(halaman_penjaga(r, TEKS_PENJAGA_RESET) and not surat_baru and k.Page(r.body).form("kc-passwd-update-form") is None
                        and kredensial(realm, u.id) == pw and kode_dari(r, realm) is None,
                        f"[{realm}] R5.3: pilih pengguna dan email dilewati (ACTION_TOKEN_USER_ID), penjaga mode reset tetap menolak, password tetap",
                        f"HTTP {r.status}")
        # R5.3b: dari sesi tautan aktivasi (execute-actions) jalur di atas tidak terjangkau di 26.8.2: sesi itu beraksi
        # REQUIRED_ACTIONS, dan SessionCodeChecks.verifyActiveAndValidAction menjawab "Halaman telah kedaluwarsa" sebelum
        # alur reset berjalan. Ini bukan bukti penjaga; dicatat agar perubahan perilaku Keycloak terdeteksi.
        u = UserUji(realm, "r53b", email_terverifikasi=False)
        pw = kredensial(realm, u.id)
        _, link = tautan_aksi(realm, u.id, AKSI_AKTIVASI_HR)
        if link:
            b = k.Browser(BASE)
            r = buka_tautan(b, link)
            f = k.Page(r.body).form("kc-passwd-update-form")
            q = urllib.parse.parse_qs(urllib.parse.urlsplit(k.unescape(f["action"])).query) if f else {}
            if periksa(f is not None and q.get("tab_id") and q.get("client_id"), f"[{realm}] R5.3b: sesi tautan aktivasi di formulir ubah password"):
                r = ikuti(b, b.open(f"{BASE}/realms/{realm}/login-actions/reset-credentials?"
                                    + urllib.parse.urlencode({"client_id": q["client_id"][0], "tab_id": q["tab_id"][0]})))
                periksa(r.status == 200 and "Halaman telah kedaluwarsa" in k.unescape(r.body or "") and not k.Page(r.body).forms
                        and kredensial(realm, u.id) == pw and kode_dari(r, realm) is None,
                        f"[{realm}] R5.3b: reset-credentials dari sesi token aksi execute-actions = halaman kedaluwarsa (tak terjangkau), password tetap",
                        f"HTTP {r.status}")

        # O5 (KEPUTUSAN-848, TD-198 syarat review td192-ulang R4): jalur pemasangan kredensial di luar tautan untuk akun
        # tanpa nomor terverifikasi. (a) Password admin (sementara dan tetap; worker tidak berhak, ADR-030): login tetap
        # ditolak gerbang seperti password salah, tanpa LOGIN dan tanpa sesi, jadi akun tidak teraktivasi backend.
        for sementara in (True, False):
            tag = "sementara" if sementara else "tetap"
            surel = f"t31-o5-{tag}-{secrets.token_hex(3)}@uji.invalid"
            r = ADMIN.call("POST", f"{realm}/users", {"username": surel, "email": surel, "enabled": True, "emailVerified": True,
                                                     "attributes": {"rs_wa_phone_pending": [nomor_uji()]}})
            if not periksa(r.status == 201, f"[{realm}] O5 password admin {tag}: pengguna tanpa nomor terverifikasi dibuat"):
                continue
            uid = r.location.rsplit("/", 1)[1]
            USER_UJI.append((realm, uid))
            sandi = "Admin-" + secrets.token_urlsafe(12)
            st = ADMIN.call("PUT", f"{realm}/users/{uid}/reset-password", {"type": "password", "value": sandi, "temporary": sementara}).status
            awal_ms = int(time.time() * 1000) - 5000
            b, _, r = mulai(realm)
            r = kirim_password(b, r, surel, sandi)
            time.sleep(1)
            ev = ADMIN.get(f"{realm}/events?user={uid}&type=LOGIN&dateFrom={awal_ms}&max=20") or []
            periksa(st == 204 and pesan_galat(r) == PESAN_SERAGAM and kode_dari(r, realm) is None
                    and k.Page(r.body).form("kc-passwd-update-form") is None and not formulir_f2(realm, r)
                    and ev == [] and ADMIN.get(f"{realm}/users/{uid}/sessions") == [],
                    f"[{realm}] O5 password admin {tag} pada akun tanpa nomor: login ditolak seperti password salah, tanpa LOGIN dan sesi",
                    f"reset-password HTTP {st}, pesan {pesan_galat(r)!r}, LOGIN {len(ev)}")

        # (b) Masa tenggang token aksi (SRC-1638 c-i): tautan aktivasi dibuka sebelum kedaluwarsa, nomor dikirim
        # sesudahnya. rs-wa-enroll memeriksa exp token aksi sebelum kirim kode dan sebelum pengikatan: tidak ada kode,
        # nomor tidak diikat. Password yang sudah disimpan sebelum kedaluwarsa tetap ada (aksi Keycloak bawaan), tetapi
        # akun tanpa nomor tidak dapat login (gerbang), jadi tidak teraktivasi; jalan keluarnya tautan baru.
        surel = f"t31-o5-tenggang-{secrets.token_hex(3)}@uji.invalid"
        r = ADMIN.call("POST", f"{realm}/users", {"username": surel, "email": surel, "enabled": True, "emailVerified": False,
                                                 "attributes": {"rs_wa_phone_pending": [nomor_uji()]}})
        if periksa(r.status == 201, f"[{realm}] O5 masa tenggang: pengguna seperti buatan worker dibuat"):
            uid = r.location.rsplit("/", 1)[1]
            USER_UJI.append((realm, uid))
            umur = 25
            dibuat = time.time()
            st, link = tautan_aksi(realm, uid, AKSI_AKTIVASI_HR, lifespan=umur)
            sandi = "Tenggang-" + secrets.token_urlsafe(12)
            b = k.Browser(BASE)
            r = buka_tautan(b, link, sandi) if link else None
            if periksa(r is not None and k.Page(r.body).form("kc-rs-wa-enroll-form") is not None,
                       f"[{realm}] O5 masa tenggang: tautan dibuka sebelum kedaluwarsa, sampai formulir nomor WhatsApp"):
                time.sleep(max(0.0, dibuat + umur + 3 - time.time()))
                sebelum_relay = jumlah_tantangan_relay()
                r = kirim_enroll(b, r, {"send": "1"})
                a = {n: v[0] for n, v in (ADMIN.get(f"{realm}/users/{uid}").get("attributes") or {}).items() if v}
                periksa("Tautan ini sudah kedaluwarsa" in k.unescape(r.body or "") and jumlah_tantangan_relay() == sebelum_relay
                        and "rs_wa_phone" not in a and k.Page(r.body).form("kc-rs-wa-enroll-form") is None,
                        f"[{realm}] O5 masa tenggang: kirim kode sesudah token aksi kedaluwarsa ditolak, relay diam, nomor tidak diikat",
                        f"HTTP {r.status}, atribut {sorted(a)}")
                awal_ms = int(time.time() * 1000) - 5000
                b2, _, r2 = mulai(realm)
                r2 = kirim_password(b2, r2, surel, sandi)
                time.sleep(1)
                ev = ADMIN.get(f"{realm}/events?user={uid}&type=LOGIN&dateFrom={awal_ms}&max=20") or []
                periksa(pesan_galat(r2) == PESAN_SERAGAM and kode_dari(r2, realm) is None and ev == [],
                        f"[{realm}] O5 masa tenggang: password tersimpan sebelum kedaluwarsa tidak cukup untuk login (gerbang), tanpa LOGIN")

        # R5.5: tautan aktivasi era TOTP (CONFIGURE_TOTP kini mati) saat peralihan.
        u = UserUji(realm, "r55", email_terverifikasi=False)
        awal_ms = int(time.time() * 1000) - 5000
        st, link = tautan_aksi(realm, u.id, ["VERIFY_EMAIL", "UPDATE_PASSWORD", "CONFIGURE_TOTP"])
        print(f"  INFO [{realm}] butir verifikasi 4 (R5.5): execute-actions-email dengan CONFIGURE_TOTP yang dimatikan: HTTP {st}")
        if link:
            sandi = "Peralihan-" + secrets.token_urlsafe(12)
            b = k.Browser(BASE)
            r = buka_tautan(b, link, sandi)
            ev = ADMIN.get(f"{realm}/events?user={u.id}&type=LOGIN&dateFrom={awal_ms}&max=20") or []
            jenis = [c[0] for c in kredensial(realm, u.id)]
            print(f"  INFO [{realm}] R5.5: halaman akhir HTTP {r.status}, kredensial {jenis}, TOTP form "
                  f"{'tampil' if k.Page(r.body).form('kc-totp-settings-form') else 'tidak tampil'}")
            periksa(kode_dari(r, realm) is None and ev == [] and "otp" not in jenis, f"[{realm}] R5.5: tanpa code=, tanpa LOGIN, tanpa kredensial OTP")
            b3, _, r3 = mulai(realm)
            r3 = kirim_password(b3, r3, u.email, sandi)
            periksa(kode_dari(r3, realm) is None and pesan_galat(r3) == PESAN_SERAGAM and k.Page(r3.body).form("kc-rs-wa-otp-form") is None,
                    f"[{realm}] R5.5: password dari tautan era TOTP ditolak gerbang seperti password salah (akun tanpa nomor)")
        else:
            periksa(st in (400, 204), f"[{realm}] R5.5: tautan era TOTP ditolak saat dikirim (gagal-tertutup)", f"HTTP {st}")

        # 11: atribut rs_wa_* tidak dapat ditulis pengguna (konsol akun mati, izin hanya admin) dan pemindaian event.
        u = user_wa(realm, "p11")
        nomor_dipakai.append(u.nomor)
        b, verifier, r = mulai(realm)
        r = kirim_password(b, r, u.email, u.password)
        r = kirim_f2(realm, b, r, OTP_KODE)
        code = kode_dari(r, realm)
        t = tukar_kode(realm, code, verifier) if code else None
        if t is not None and t.status == 200:
            h = {"Authorization": "Bearer " + t.json()["access_token"]}
            w = k.request("POST", f"{BASE}/realms/{realm}/account", headers=h,
                          data={"email": u.email, "attributes": {"rs_wa_phone": [nomor_uji()], "rs_wa_recovery_bound_at": ["2000-01-01T00:00:00Z"]}})
            a = (ADMIN.get(f"{realm}/users/{u.id}").get("attributes") or {})
            periksa(w.status in (401, 403, 404) and a.get("rs_wa_phone") == [u.nomor] and "rs_wa_recovery_bound_at" not in a,
                    f"[{realm}] 11: pengguna tidak dapat menulis rs_wa_* lewat Account REST", f"HTTP {w.status}")
        semua = json.dumps((ADMIN.get(f"{realm}/events?max=1000") or []) + (ADMIN.get(f"{realm}/admin-events?max=1000") or []))
        bocor = [n for n in nomor_dipakai if n and (n in semua or n[3:] in semua)] + (["kode"] if OTP_KODE in semua else [])
        periksa(bocor == [], f"[{realm}] 11: event pengguna dan admin tanpa nomor uji atau kode", f"{len(bocor)} temuan")
    finally:
        pulihkan_smtp(realm, asli)


def cek_r6_autentikasi_ulang(realm):
    """A32-T6 R6 (TD-112): kc_action=UPDATE_PASSWORD dan CONFIGURE_RECOVERY_AUTHN_CODES segera sesudah login (di bawah
    KC_ACTION_MAX_AGE 300 detik) tetap meminta autentikasi ulang penuh (password lalu kode WhatsApp) sebelum formulir aksi."""
    print(f"== [{realm}] R6: kc_action sensitif memaksa autentikasi ulang penuh")
    u = user_wa(realm, "r6")
    b, _, r = mulai(realm)
    r = kirim_password(b, r, u.email, u.password)
    r = kirim_f2(realm, b, r, OTP_KODE)
    if not periksa(kode_dari(r, realm) is not None, f"[{realm}] R6: login pertama berhasil (sesi SSO segar)"):
        return
    for aksi, form_aksi in (("UPDATE_PASSWORD", "kc-passwd-update-form"), ("CONFIGURE_RECOVERY_AUTHN_CODES", "kc-recovery-codes-settings-form")):
        time.sleep(1.1)
        _, r = mulai_aksi(realm, b, aksi)
        f = k.Page(r.body).form("kc-form-login")
        periksa(f is not None and k.Page(r.body).form(form_aksi) is None and kode_dari(r, realm) is None,
                f"[{realm}] R6 kc_action={aksi} dalam 300 detik: formulir password autentikasi ulang, bukan formulir aksi",
                "formulir aksi langsung tampil" if k.Page(r.body).form(form_aksi) else f"HTTP {r.status}")
        if f is None:
            continue
        r = kirim_password_ulang(b, r, u.password)
        periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and k.Page(r.body).form(form_aksi) is None,
                f"[{realm}] R6 kc_action={aksi}: sesudah password, kode WhatsApp diminta sebelum formulir aksi")
        if aksi == "UPDATE_PASSWORD":
            r = kirim_f2(realm, b, r, OTP_KODE)
            periksa(k.Page(r.body).form(form_aksi) is not None, f"[{realm}] R6 kc_action={aksi}: sesudah kode benar formulir aksi tampil")


def cek_direct_grant_wa(realm):
    """A32-T6 skenario 10 (B4, KEPUTUSAN-839): klien uji sementara dengan direct grant aktif tetap tidak mendapat token,
    karena alur direct grant realm hanya deny-access-authenticator; tanpa validasi password (tanpa oracle, tanpa hitungan)."""
    print(f"== [{realm}] direct grant selalu ditolak (B4)")
    u = user_wa(realm, "dg")
    cid = f"t31-dg-{secrets.token_hex(3)}"
    rahasia = secrets.token_urlsafe(24)
    r = ADMIN.call("POST", f"{realm}/clients", {"clientId": cid, "publicClient": False, "secret": rahasia, "standardFlowEnabled": False,
                                                "directAccessGrantsEnabled": True})
    if not periksa(r.status == 201, f"[{realm}] klien uji direct grant dibuat", f"HTTP {r.status}"):
        return
    kid = r.location.rsplit("/", 1)[1]
    try:
        hasil = {}
        for nama, sandi in (("password benar", u.password), ("password salah", "Salah-" + secrets.token_hex(6))):
            t = k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/token",
                          form={"grant_type": "password", "client_id": cid, "client_secret": rahasia, "username": u.email, "password": sandi})
            try:
                isi = t.json() or {}
            except ValueError:
                isi = {"_bukan_json": (t.body or "")[:120]}
            hasil[nama] = (t.status, isi.get("error"), "access_token" in isi)
        periksa(all(not tok for _, _, tok in hasil.values()) and hasil["password benar"][:2] == hasil["password salah"][:2],
                f"[{realm}] direct grant: tanpa token, jawaban password benar = password salah (tanpa oracle)", str(hasil))
        time.sleep(1)
        periksa(percobaan_gagal(realm, u.id).get("numFailures", 0) == 0, f"[{realm}] direct grant: tidak dihitung brute force")
    finally:
        ADMIN.call("DELETE", f"{realm}/clients/{kid}")


# ------------------------------------------------------------------ TD-204: kode WhatsApp faktor kedua bawaan

TEKS_PILIHAN = {"wa": "Kode WhatsApp", "rc": "Kode pemulihan"}
WARN_DEFAULT_2FA = "rs-wa-default-2fa: susunan alur tidak sesuai"
WARN_REQ_ALT = "REQUIRED and ALTERNATIVE elements at same level"


def id_eksekusi(realm):
    """ID eksekusi alur korporat: wa/rc (rs-wa-2fa), wa_reset/rc_reset (rs-wa-reset-2fa), default (rs-wa-second-factor), gate (rs-wa-forms),
    default_reset (rs-wa-reset-second-factor)."""
    def satu(alias, prov):
        ids = [e["id"] for e in flow_exec(realm, alias) if e.get("providerId") == prov and e.get("level", 0) == 0]
        return ids[0] if len(ids) == 1 else None
    return {
        "wa": satu("rs-wa-2fa", "rs-wa-otp-form"), "rc": satu("rs-wa-2fa", "auth-recovery-authn-code-form"),
        "wa_reset": satu("rs-wa-reset-2fa", "rs-wa-otp-form"), "rc_reset": satu("rs-wa-reset-2fa", "auth-recovery-authn-code-form"),
        "default": satu("rs-wa-second-factor", "rs-wa-default-2fa"), "gate": satu("rs-wa-forms", "rs-wa-gate"),
        "default_reset": satu("rs-wa-reset-second-factor", "rs-wa-default-2fa"),
    }


def tunggu_relay(harap, detik=6):
    """Jumlah permintaan tantangan otp-relay sesudah menunggu log mencapai `harap` (atau batas waktu)."""
    n = jumlah_tantangan_relay()
    for _ in range(detik * 2):
        if n >= harap:
            break
        time.sleep(0.5)
        n = jumlah_tantangan_relay()
    return n


def halaman_wa_bawaan(r, realm):
    """Halaman pertama sesudah password/tautan: kode WhatsApp dengan "Coba cara lain", bukan kode pemulihan, tanpa code=."""
    p = k.Page(r.body)
    return (p.form("kc-rs-wa-otp-form") is not None and p.form("kc-select-try-another-way-form") is not None
            and p.form("kc-recovery-code-login-form") is None and kode_dari(r, realm) is None)


def coba_cara_lain(b, r):
    """POST "Coba cara lain"; (respons layar pemilihan, daftar authenticationExecution yang ditawarkan)."""
    f = k.Page(r.body).form("kc-select-try-another-way-form")
    if not f:
        return r, []
    r = ikuti(b, b.open(f["action"], f["inputs"]))
    return r, [f_["inputs"].get("authenticationExecution") for f_ in k.Page(r.body).forms if f_["id"] == "kc-select-credential-form"]


def pilih_eksekusi(b, r, eks):
    sel = [f_ for f_ in k.Page(r.body).forms if f_["id"] == "kc-select-credential-form" and f_["inputs"].get("authenticationExecution") == eks]
    return ikuti(b, b.open(sel[0]["action"], sel[0]["inputs"])) if sel else r


def kirim_kode_pemulihan(b, r, kode):
    f = k.Page(r.body).form("kc-recovery-code-login-form")
    if not f:
        return None
    time.sleep(JEDA)
    return ikuti(b, b.open(f["action"], dict(f["inputs"], recoveryCodeInput=kode)))


def amr_dari(realm, r, verifier):
    code = kode_dari(r, realm) if r is not None else None
    t = tukar_kode(realm, code, verifier) if code else None
    return klaim(t.json()["access_token"]).get("amr") if t is not None and t.status == 200 else None


def tanpa_coba_cara_lain(r):
    """R-3 review kode TD-204: halaman tanpa formulir dan tautan "Coba cara lain" (template.ftl hanya bila pilihan > 1)."""
    return k.Page(r.body).form("kc-select-try-another-way-form") is None and 'id="try-another-way"' not in (r.body or "")


def tujuan_tantangan_relay():
    """R-5 review kode TD-204: nilai `purpose` setiap event mfa_challenge di log otp-relay, berurutan (tanpa nomor/kode)."""
    r = docker_out("logs", OTP_RELAY)
    hasil = []
    for baris in (r.stdout + r.stderr).splitlines():
        if "mfa_challenge" in baris:
            m = re.search(r'"?purpose"?\s*[:=]\s*"?([a-z_]+)', baris)
            # Ringkasan permintaan tanpa otorisasi (purpose "none", mfa_challenge_unauthorized) bukan tantangan HR.
            if not (m and m.group(1) == "none"):
                hasil.append(m.group(1) if m else None)
    return hasil


def bukan_lolos(r, realm):
    """Pilihan eksekusi ditolak: tanpa code=, tanpa formulir faktor kedua, password baru, atau aksi."""
    p = k.Page(r.body)
    return (kode_dari(r, realm) is None and p.form("kc-recovery-code-login-form") is None and p.form("kc-rs-wa-otp-form") is None
            and p.form("kc-passwd-update-form") is None and p.form("kc-recovery-codes-settings-form") is None)


def cek_urutan_faktor(realm):
    """TD-204 (KEPUTUSAN-872–878, rancangan revisi 2 §3.5): kode WhatsApp faktor kedua bawaan untuk HR yang menyimpan kode
    pemulihan (S1–S11) dan skenario negatif F3 review (cookie SSO, atur ulang B1/pemulihan menunggu dengan relay 0
    permintaan, autentikasi ulang prompt=login/max_age/kc_action, pilihan eksekusi di luar daftar). Setiap bagian memakai
    pengguna sendiri (batas otp-relay 5 kirim per akun per 15 menit, KEPUTUSAN-849). S11 selalu diperiksa (finally)."""
    print(f"== [{realm}] TD-204: kode WhatsApp faktor kedua bawaan, kode pemulihan lewat 'Coba cara lain'")
    try:
        _cek_urutan_faktor_isi(realm)
    finally:
        # S11: tanpa WARNING susunan alur rs-wa-default-2fa dan tanpa peringatan REQUIRED/ALTERNATIVE setingkat.
        log = docker_out("logs", "--since", MULAI_UJI, KC_CONTAINER)
        semua = log.stdout + log.stderr
        periksa(log.returncode == 0, f"[{realm}] S11: log Keycloak sejak awal run terbaca", log.stderr[-300:])
        periksa(WARN_DEFAULT_2FA not in semua, f"[{realm}] S11: log Keycloak tanpa WARNING '{WARN_DEFAULT_2FA}'")
        periksa(WARN_REQ_ALT not in semua, f"[{realm}] S11: log Keycloak tanpa peringatan '{WARN_REQ_ALT}'")


def _cek_urutan_faktor_isi(realm):
    ids = id_eksekusi(realm)
    periksa(all(ids.values()), f"[{realm}] TD-204: eksekusi kode WhatsApp, kode pemulihan, gerbang, dan rs-wa-default-2fa ditemukan tunggal", str(ids))

    # S1, S7, S10: login HR berkode pemulihan.
    u = user_mfa(realm, "urut1")
    if not periksa(u is not None and len(u.recovery) == 12, f"[{realm}] S1: HR uji menyimpan 12 kode pemulihan"):
        return
    n0 = tunggu_relay(0)
    b, verifier, r = mulai(realm)
    periksa(k.Page(r.body).form("kc-form-login") is not None and tanpa_coba_cara_lain(r),
            f"[{realm}] R-3: halaman password awal tanpa tautan 'Coba cara lain'")
    r = kirim_password(b, r, u.email, u.password)
    periksa(halaman_wa_bawaan(r, realm), f"[{realm}] S1: sesudah password, formulir kode WhatsApp dengan 'Coba cara lain' (bukan kode pemulihan)",
            str([f_["id"] for f_ in k.Page(r.body).forms]))
    periksa(tunggu_relay(n0 + 1) == n0 + 1, f"[{realm}] S1: otp-relay menerima tepat satu permintaan kode", f"{n0} -> {jumlah_tantangan_relay()}")
    tujuan = tujuan_tantangan_relay()
    periksa(tujuan[-1:] == ["login"], f"[{realm}] R-5 S1: permintaan kode ke otp-relay ber-purpose login", str(tujuan[-1:]))
    time.sleep(1)
    periksa(percobaan_gagal(realm, u.id).get("numFailures", 0) == 0, f"[{realm}] S10: rs-wa-default-2fa tidak menambah hitungan brute force")
    if k.Page(r.body).form("kc-rs-wa-otp-form") is not None:
        r = kirim_kode_wa(b, r, kode_f2_salah(realm, u))[2]
        time.sleep(1)
        bf = percobaan_gagal(realm, u.id)
        periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and bf.get("numFailures", 0) == 1 and kode_dari(r, realm) is None,
                f"[{realm}] S10: kode WhatsApp salah sebagai faktor bawaan dihitung brute force (otp), tanpa code=", str(bf))
        r = kirim_kode_wa(b, r, OTP_KODE)[2]
        amr = amr_dari(realm, r, verifier)
        periksa(amr == ["pwd", "wa_otp"], f"[{realm}] S7: login lewat faktor bawaan, amr persis [pwd, wa_otp] (rs-wa-default-2fa tanpa nilai amr)", str(amr))

    # S4, S5: "Coba cara lain" dari halaman kode WhatsApp, pilihan bertahan saat muat ulang, kode pemulihan sah.
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, u.email, u.password)
    n1 = tunggu_relay(n0 + 2)
    r, pil = coba_cara_lain(b, r)
    periksa(sorted(pil, key=str) == sorted([ids["wa"], ids["rc"]], key=str),
            f"[{realm}] S4: layar pemilihan memuat tepat kode WhatsApp dan kode pemulihan subalur faktor kedua (tanpa rs-wa-default-2fa, gerbang, atau eksekusi alur lain)",
            f"ditawarkan {pil}")
    isi = k.unescape(r.body or "")
    periksa(all(t in isi for t in TEKS_PILIHAN.values()) and "-display-name" not in isi and "-help-text" not in isi and "Recovery Authentication Code" not in isi,
            f"[{realm}] S4: nama pilihan 'Kode WhatsApp' dan 'Kode pemulihan' berbahasa Indonesia, tanpa kunci pesan mentah")
    periksa(k.Page(r.body).form("kc-select-try-another-way-form") is None,
            f"[{realm}] S4: layar pemilihan tidak menampilkan tautan 'Coba cara lain' lagi")
    r = pilih_eksekusi(b, r, ids["rc"])
    f = k.Page(r.body).form("kc-recovery-code-login-form")
    if periksa(f is not None, f"[{realm}] S4: memilih kode pemulihan menampilkan formulir kode pemulihan"):
        # Muat ulang peramban: URL aksi formulir tanpa session_code (SessionCodeChecks mengizinkan muat ulang eksekusi terakhir).
        q = urllib.parse.parse_qs(urllib.parse.urlsplit(html.unescape(f["action"])).query)
        muat = f"{BASE}/realms/{realm}/login-actions/authenticate?" + urllib.parse.urlencode(
            {n: v[0] for n, v in q.items() if n != "session_code"})
        r2 = ikuti(b, b.open(muat))
        periksa(k.Page(r2.body).form("kc-recovery-code-login-form") is not None and k.Page(r2.body).form("kc-rs-wa-otp-form") is None,
                f"[{realm}] S5: muat ulang halaman sesudah memilih kode pemulihan tetap kode pemulihan (pilihan HR tidak ditimpa)", f"HTTP {r2.status}")
        periksa(tunggu_relay(n1, 2) == n1, f"[{realm}] S5: tanpa permintaan kode WhatsApp tambahan", f"{n1} -> {jumlah_tantangan_relay()}")
        r = kirim_kode_pemulihan(b, r2 if k.Page(r2.body).form("kc-recovery-code-login-form") else r, u.recovery[0])
        amr = amr_dari(realm, r, verifier)
        periksa(amr == ["pwd", "rcode"], f"[{realm}] S4: kode pemulihan lewat 'Coba cara lain' menerbitkan token, amr [pwd, rcode] (cadangan sah)", str(amr))

    # S6: sesi autentikasi baru kembali ke kode WhatsApp lebih dulu.
    b, _, r = mulai(realm)
    r = kirim_password(b, r, u.email, u.password)
    periksa(halaman_wa_bawaan(r, realm), f"[{realm}] S6: login berikutnya sesudah memakai kode pemulihan kembali ke kode WhatsApp lebih dulu")

    # S3: HR tanpa kode pemulihan: kode WhatsApp tanpa "Coba cara lain" (pilihan = 1).
    u3 = user_wa(realm, "urut3")
    b3, _, r = mulai(realm)
    r = kirim_password(b3, r, u3.email, u3.password)
    periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and k.Page(r.body).form("kc-select-try-another-way-form") is None,
            f"[{realm}] S3: HR tanpa kode pemulihan: kode WhatsApp tanpa 'Coba cara lain'")

    # S8: pilihan eksekusi di luar daftar ditolak (sebelum password dan dari halaman kode WhatsApp).
    u8 = user_wa(realm, "urut8")
    n8 = tunggu_relay(0)
    for nama in ("wa", "rc"):
        b8, _, r = mulai(realm)
        f = k.Page(r.body).form("kc-form-login")
        r = ikuti(b8, b8.open(f["action"], {"authenticationExecution": ids[nama]})) if f else r
        periksa(f is not None and bukan_lolos(r, realm), f"[{realm}] S8: authenticationExecution={nama} sebelum password ditolak (tanpa formulir faktor kedua, tanpa code=)",
                f"HTTP {r.status}")
    periksa(tunggu_relay(n8, 2) == n8, f"[{realm}] S8: pilihan sebelum password tidak meminta kode ke otp-relay")
    # R-4 review kode TD-204: varian dengan kredensial SAH ditambah authenticationExecution di POST formulir password yang
    # sama. Ditolak (tanpa code=, tanpa formulir faktor kedua, relay 0); kontrol positif: kredensial yang sama tanpa
    # authenticationExecution sampai ke formulir kode WhatsApp (penolakan bukan karena kredensial).
    u8c = user_wa(realm, "urut8c")
    n8c = tunggu_relay(0)
    for nama in ("wa", "rc"):
        b8, _, r = mulai(realm)
        f = k.Page(r.body).form("kc-form-login")
        if f:
            time.sleep(JEDA)
            r = ikuti(b8, b8.open(f["action"], {"username": u8c.email, "password": u8c.password, "credentialId": "",
                                                "authenticationExecution": ids[nama]}))
        periksa(f is not None and bukan_lolos(r, realm),
                f"[{realm}] R-4 S8: kredensial sah + authenticationExecution={nama} sebelum password ditolak (tanpa formulir faktor kedua, tanpa code=)",
                f"HTTP {r.status}")
    periksa(tunggu_relay(n8c, 2) == n8c, f"[{realm}] R-4 S8: kredensial sah + pilihan sebelum password tidak meminta kode ke otp-relay",
            f"{n8c} -> {jumlah_tantangan_relay()}")
    b8, _, r = mulai(realm)
    r = kirim_password(b8, r, u8c.email, u8c.password)
    periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and tunggu_relay(n8c + 1) == n8c + 1,
            f"[{realm}] R-4 S8 kontrol: kredensial yang sama tanpa authenticationExecution sampai ke formulir kode WhatsApp")
    for nama in ("default", "gate"):
        b8, _, r = mulai(realm)
        r = kirim_password(b8, r, u8.email, u8.password)
        f = k.Page(r.body).form("kc-rs-wa-otp-form")
        if not f:
            periksa(False, f"[{realm}] S8: halaman kode WhatsApp untuk uji pilihan {nama}")
            continue
        r = ikuti(b8, b8.open(f["action"], {"authenticationExecution": ids[nama]}))
        periksa(bukan_lolos(r, realm), f"[{realm}] S8: authenticationExecution={nama} dari halaman kode WhatsApp ditolak (di luar daftar pilihan)", f"HTTP {r.status}")
    # Pengguna kedua: batas relay per akun (setiap percobaan membuka halaman kode WhatsApp baru).
    u8b = user_wa(realm, "urut8b")
    for nama in ("wa_reset", "rc_reset", "default_reset"):
        b8, _, r = mulai(realm)
        r = kirim_password(b8, r, u8b.email, u8b.password)
        f = k.Page(r.body).form("kc-rs-wa-otp-form")
        r = ikuti(b8, b8.open(f["action"], {"authenticationExecution": ids[nama]})) if f else r
        periksa(f is not None and bukan_lolos(r, realm), f"[{realm}] S8: authenticationExecution={nama} (alur lain) dari halaman kode WhatsApp ditolak", f"HTTP {r.status}")
    b8, _, r = mulai(realm)
    r = kirim_password(b8, r, u8b.email, u8b.password)
    periksa(k.Page(r.body).form("kc-rs-wa-otp-form") is not None and kode_dari(r, realm) is None,
            f"[{realm}] S8: sesudah pilihan ditolak, login berikutnya tetap meminta faktor kedua")

    # F3: jalur cookie SSO dan autentikasi ulang prompt=login / max_age=0 untuk HR berkode pemulihan.
    uc = user_mfa(realm, "urutsso")
    if uc is not None:
        b, verifier, r = mulai(realm)
        r = kirim_password(b, r, uc.email, uc.password)
        r = kirim_f2(realm, b, r, OTP_KODE)
        a1 = amr_dari(realm, r, verifier)
        nc = tunggu_relay(0)
        b, v2, r = mulai(realm, browser=b)
        periksa(kode_dari(r, realm) is not None and k.Page(r.body).form("kc-rs-wa-otp-form") is None,
                f"[{realm}] F3 cookie SSO: HR berkode pemulihan mendapat code= tanpa formulir (rs-wa-default-2fa tidak berjalan di jalur cookie)")
        a2 = amr_dari(realm, r, v2)
        periksa(a1 == ["pwd", "wa_otp"] and a2 == ["pwd", "wa_otp"] and tunggu_relay(nc, 2) == nc,
                f"[{realm}] F3 cookie SSO: amr tetap [pwd, wa_otp], tanpa permintaan kode baru", f"{a1} {a2}")
        for nama, ekstra in (("prompt=login", {"prompt": "login"}), ("max_age=0", {"max_age": "0"})):
            time.sleep(1.1)
            b, v3, r = mulai(realm, browser=b, ekstra=ekstra)
            r = ikuti(b, r)
            if not periksa(k.Page(r.body).form("kc-form-login") is not None, f"[{realm}] F3 {nama}: formulir password autentikasi ulang"):
                continue
            periksa(tanpa_coba_cara_lain(r), f"[{realm}] R-3 F3 {nama}: halaman password autentikasi ulang tanpa tautan 'Coba cara lain'")
            r = kirim_password_ulang(b, r, uc.password)
            periksa(halaman_wa_bawaan(r, realm), f"[{realm}] F3 {nama}: sesudah password, kode WhatsApp lebih dulu (bukan kode pemulihan)")
            if nama == "prompt=login":
                r = kirim_kode_wa(b, r, OTP_KODE)[2]
                a3 = amr_dari(realm, r, v3)
                periksa(a3 == ["pwd", "wa_otp"], f"[{realm}] F3 {nama}: amr [pwd, wa_otp] sesudah kode benar", str(a3))
    uk = user_mfa(realm, "urutaksi")
    if uk is not None:
        b, _, r = mulai(realm)
        r = kirim_password(b, r, uk.email, uk.password)
        r = kirim_f2(realm, b, r, OTP_KODE)
        if periksa(kode_dari(r, realm) is not None, f"[{realm}] F3 kc_action: sesi SSO HR berkode pemulihan"):
            time.sleep(1.1)
            _, r = mulai_aksi(realm, b, "UPDATE_PASSWORD")
            if periksa(k.Page(r.body).form("kc-form-login") is not None, f"[{realm}] F3 kc_action=UPDATE_PASSWORD: autentikasi ulang diminta (R6)"):
                r = kirim_password_ulang(b, r, uk.password)
                periksa(halaman_wa_bawaan(r, realm) and k.Page(r.body).form("kc-passwd-update-form") is None,
                        f"[{realm}] F3 kc_action=UPDATE_PASSWORD: sesudah password, kode WhatsApp lebih dulu, formulir aksi belum tampil")

    # S2 dan F3 atur ulang: kode WhatsApp lebih dulu; pemulihan menunggu dan B1 ditolak penjaga tanpa permintaan ke relay.
    ur = user_mfa(realm, "urutreset")
    if ur is not None:
        link = minta_atur_ulang(realm, ur.email)
        if periksa(link is not None, f"[{realm}] S2: email atur ulang terkirim"):
            b2 = k.Browser(BASE)
            nr2 = tunggu_relay(0)
            r = buka_tautan(b2, link)
            periksa(halaman_wa_bawaan(r, realm) and k.Page(r.body).form("kc-passwd-update-form") is None,
                    f"[{realm}] S2: tautan atur ulang HR berkode pemulihan membuka kode WhatsApp (purpose=reset) lebih dulu, 'Coba cara lain' tersedia")
            tujuan = tujuan_tantangan_relay() if tunggu_relay(nr2 + 1) == nr2 + 1 else []
            periksa(tujuan[-1:] == ["reset"], f"[{realm}] R-5 S2: permintaan kode ke otp-relay ber-purpose reset", str(tujuan[-1:]))
            r, pil = coba_cara_lain(b2, r)
            periksa(sorted(pil, key=str) == sorted([ids["wa_reset"], ids["rc_reset"]], key=str),
                    f"[{realm}] S2: pilihan atur ulang tepat kode WhatsApp dan kode pemulihan subalur atur ulang", str(pil))
    kasus = [("pemulihan menunggu", {"rs_wa_reset_pending": NIAT_PULIH}, None),
             ("B1 pemulihan 1 jam lalu", {}, time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - 3600)))]
    for nama, attr, terikat in kasus:
        un = user_mfa(realm, "urutb1")
        if un is None:
            periksa(False, f"[{realm}] F3 atur ulang '{nama}': HR uji berkode pemulihan")
            continue
        ok = (not attr or atur_atribut(realm, un.id, **attr)) and (terikat is None or atur_atribut_db(realm, un.id, "rs_wa_recovery_bound_at", terikat))
        if not periksa(ok, f"[{realm}] F3 atur ulang '{nama}': atribut tersimpan"):
            continue
        link = minta_atur_ulang(realm, un.email)
        if not periksa(link is not None, f"[{realm}] F3 atur ulang '{nama}': email atur ulang terkirim"):
            continue
        nr = tunggu_relay(0)
        r = buka_tautan(k.Browser(BASE), link)
        periksa(halaman_penjaga(r, TEKS_PENJAGA_RESET) and kode_dari(r, realm) is None,
                f"[{realm}] F3 atur ulang '{nama}': halaman penjaga mode reset, tanpa formulir kode", f"HTTP {r.status}")
        periksa(tunggu_relay(nr + 1, 3) == nr, f"[{realm}] F3 atur ulang '{nama}': otp-relay menerima 0 permintaan (penjaga sebelum faktor kedua)",
                f"{nr} -> {jumlah_tantangan_relay()}")

    # S9: relay mati, HR berkode pemulihan: halaman kode WhatsApp "belum terkirim", cadangan kode pemulihan tetap jalan.
    u9 = user_mfa(realm, "urutmati")
    if u9 is not None:
        r_log = docker_out("logs", OTP_RELAY)
        start_awal = (r_log.stdout + r_log.stderr).count("mfa_relay_started")
        docker_out("stop", "-t", "2", OTP_RELAY)
        try:
            b, verifier, r = mulai(realm)
            r = kirim_password(b, r, u9.email, u9.password)
            periksa(halaman_wa_bawaan(r, realm) and "Kode belum dapat dikirim" in k.unescape(r.body),
                    f"[{realm}] S9 relay mati: halaman pertama kode WhatsApp 'belum terkirim' dengan 'Coba cara lain'")
            r = kirim_kode_wa(b, r, OTP_KODE)[2] if k.Page(r.body).form("kc-rs-wa-otp-form") else r
            periksa(kode_dari(r, realm) is None, f"[{realm}] S9 relay mati: kode tetap demo ditolak (tanpa tantangan aktif)")
            r, _ = coba_cara_lain(b, r)
            r = pilih_eksekusi(b, r, ids["rc"])
            r = kirim_kode_pemulihan(b, r, u9.recovery[0])
            amr = amr_dari(realm, r, verifier)
            periksa(amr == ["pwd", "rcode"], f"[{realm}] S9 relay mati: kode pemulihan lewat 'Coba cara lain' tetap menerbitkan token (cadangan nyata)", str(amr))
        finally:
            docker_out("start", OTP_RELAY)
            periksa(tunggu_relay_otp(start_awal + 1), f"[{realm}] otp-relay hidup lagi sesudah uji S9")



# ------------------------------------------------------------- A32-T14 B7a: reset faktor WhatsApp dengan token worker


KONTRAK_RESET = os.path.join(os.path.dirname(os.path.abspath(__file__)), "kontrak-reset-wa.json")


def token_pekerja(realm):
    """Token client credentials worker IdP (rs-backend-idp-worker); None bila gagal."""
    rahasia = os.environ.get(f"RS_KC_IDP_WORKER_{realm.upper()}_SECRET") or ""
    r = k.request("POST", f"{BASE}/realms/{realm}/protocol/openid-connect/token",
                  form={"grant_type": "client_credentials", "client_id": PEKERJA_IDP, "client_secret": rahasia})
    return r.json()["access_token"] if r.status == 200 else None


def reset_wa_kontrak(realm, tok, uid, niat, kontrak):
    """Memutar ulang urutan tulis `idp_reset_wa_factor` (kontrak-reset-wa.json versi 3, apps/rs-backend
    idp_worker.rs reset_writes) dengan token worker: GET pengguna, GET kredensial, PUT badan daftar izin, GET sesi,
    DELETE kode pemulihan, logout, GET verifikasi, GET sesi. Pencabutan sesi backend (`session_revocation`) bukan bagian
    Keycloak dan diuji test Rust. Mengembalikan dict hasil (status per panggilan, representasi awal/akhir, sesi)."""
    h = {"Authorization": "Bearer " + tok}
    path = f"{BASE}/admin/realms/{realm}/users/{uid}"
    urutan, hasil = [], {}

    def panggil(nama, metode, p, body=None):
        r = k.request(metode, p, headers=h, data=body)
        urutan.append(nama)
        return r

    r = panggil("user_full", "GET", path)
    hasil["awal"] = r.json() if r.status == 200 else None
    r = panggil("credentials", "GET", path + "/credentials")
    kred = r.json() if r.status == 200 else []
    awal = hasil["awal"] or {}
    badan = kontrak["badan_put_reset"]
    hapus = set(kontrak["atribut"]["dihapus_saat_reset"]) | set(badan["atribut_terlarang"]) | {kontrak["atribut"]["niat_reset"]}
    attrs = {n: v for n, v in (awal.get("attributes") or {}).items() if n not in hapus}
    attrs[kontrak["atribut"]["niat_reset"]] = [niat]
    # KEPUTUSAN-1198: kunci `kunci_salin_dari_get` (email) disalin apa adanya dari GET awal; tanpa email Keycloak
    # menolak PUT dengan 400 error-user-attribute-required.
    put = {"attributes": attrs, "requiredActions": badan["requiredActions"]}
    for kunci in badan["kunci_salin_dari_get"]:
        put[kunci] = awal.get(kunci)
    hasil["badan_put"] = put
    r = panggil("put_reset_attributes", "PUT", path, put)
    hasil["put"] = r.status
    if r.status != 204:
        # Galat validasi user profile Keycloak: hanya nama field dan kode pesan (tanpa nilai atribut).
        try:
            isi = r.json()
            galat = [(e.get("field"), e.get("errorMessage")) for e in (isi.get("errors") or [isi])]
        except Exception:  # noqa: BLE001 (diagnostik saja)
            galat = "badan bukan JSON"
        print(f"  INFO [{realm}] B7a PUT reset HTTP {r.status}: {galat}")
    r = panggil("sessions", "GET", path + "/sessions")
    hasil["sesi_sebelum_logout"] = [s.get("id") for s in (r.json() if r.status == 200 else [])]
    jenis_rc = next(e["jenis_kredensial"] for e in kontrak["panggilan"] if e["nama"] == "delete_credential")
    hasil["hapus_kode"] = [panggil("delete_credential", "DELETE", f"{path}/credentials/{c['id']}").status
                           for c in kred if c.get("type") == jenis_rc]
    hasil["logout"] = panggil("logout", "POST", path + "/logout").status
    r = panggil("user_full", "GET", path)
    hasil["akhir"] = r.json() if r.status == 200 else None
    r = panggil("sessions", "GET", path + "/sessions")
    hasil["sesi_sesudah"] = r.json() if r.status == 200 else None
    hasil["urutan"] = urutan
    return hasil


def selisih_reset(kontrak, awal, akhir, niat):
    """Diff penuh kontrak versi 3 (`diff`, sama dengan KcUserSnapshot::reset_diff): NAMA kunci yang berubah di luar
    rencana."""
    d = kontrak["diff"]
    beda = []
    for kunci in sorted(set(awal) | set(akhir)):
        if kunci == "attributes" or kunci in d["kunci_boleh_berubah"]:
            continue
        if kunci == "requiredActions":
            if akhir.get(kunci) not in (None, d["requiredActions_sesudah"]):
                beda.append(kunci)
        elif awal.get(kunci) != akhir.get(kunci):
            beda.append(kunci)
    a0, a1 = awal.get("attributes") or {}, akhir.get("attributes") or {}
    for n in sorted(set(a0) | set(a1)):
        if n in d["atribut_wajib_hilang"]:
            ok = not a1.get(n)
        elif n == d["atribut_wajib_niat_ini"]:
            ok = a1.get(n) == [niat]
        else:
            ok = a0.get(n) == a1.get(n)
        if not ok:
            beda.append(f"attributes.{n}")
    if d["atribut_wajib_niat_ini"] not in a1 and f"attributes.{d['atribut_wajib_niat_ini']}" not in beda:
        beda.append(f"attributes.{d['atribut_wajib_niat_ini']}")
    return beda


def cek_reset_wa_pekerja(realm):
    """A32-T14 B7a (TD-242; rancangan §2.5, §2.6, §9 B7a; KEPUTUSAN-1197; review keamanan S-2, S-5): reset faktor
    WhatsApp diputar ulang dengan token worker IdP menurut kontrak-reset-wa.json versi 3 di Keycloak sungguhan. Sesudah
    reset: sesi online dan offline kosong, tidak ada klien yang dapat menerbitkan token offline (peran offline_access
    tidak dimiliki pengguna), cookie lama kembali ke formulir password, refresh token lama ditolak, kode pemulihan lama
    hilang, atribut identitas utuh, login password-saja ditolak penjaga, tautan reenroll menuntut password saat ini lalu
    login memuat amr wa_otp; tautan bekas/kedaluwarsa ditolak; reset pengguna terkunci sementara tidak mengubah
    penghitung brute force; niat lain saat pemulihan menunggu tidak lolos aturan KEPUTUSAN-1051. Pengamatan §2.6 butir 1
    (event LOGOUT dari logout admin) dan perilaku firstName/lastName dicetak sebagai INFO."""
    print(f"== [{realm}] A32-T14 B7a reset faktor WhatsApp dengan token worker (TD-242)")
    if realm != "korporat":
        return
    with open(KONTRAK_RESET, encoding="utf-8") as f:
        kontrak = json.load(f)
    periksa(kontrak.get("versi") == 3, f"[{realm}] B7a: kontrak reset versi 3 (urutan, logout, diff)")

    # S-5: peran bawaan realm sesudah impor tanpa offline_access.
    bawaan = ADMIN.get(f"{realm}/roles/default-roles-{realm}/composites/realm")
    nama_bawaan = sorted(x["name"] for x in bawaan)
    periksa("offline_access" not in nama_bawaan, f"[{realm}] B7a: peran bawaan realm tanpa offline_access sesudah impor (S-5)",
            str(nama_bawaan))

    tok_w = token_pekerja(realm)
    if not periksa(tok_w is not None, f"[{realm}] B7a: token worker IdP terbit"):
        return
    h = {"Authorization": "Bearer " + tok_w}

    u = user_wa(realm, "b7a")
    niat_pembuat, niat = str(uuid.uuid4()), str(uuid.uuid4())
    periksa(atur_atribut(realm, u.id, rs_intent_id=niat_pembuat, rs_wa_phone_pending=nomor_uji()),
            f"[{realm}] B7a: atribut rs_intent_id dan nomor calon terpasang")
    terikat = "2026-01-01T00:00:00Z"
    ada_terikat = atur_atribut_db(realm, u.id, "rs_wa_recovery_bound_at", terikat)
    tok1 = login_wa_lengkap(realm, u)
    if not periksa(tok1 is not None and len(u.recovery) == 12, f"[{realm}] B7a: login pertama dan 12 kode pemulihan"):
        return
    # Permintaan scope offline_access ke klien BFF: tidak boleh berakhir dengan token offline (ditolak di endpoint
    # otorisasi, atau bila login berjalan, refresh token bukan Offline).
    b_off, verifier, r = mulai(realm, ekstra={"scope": "openid offline_access"})
    r = ikuti(b_off, r)
    q = urllib.parse.parse_qs(urllib.parse.urlsplit(r.location or "").query)
    if k.Page(r.body).form("kc-form-login") is not None:
        r = kirim_password(b_off, r, u.email, u.password)
        r = kirim_f2(realm, b_off, r, OTP_KODE)
        code = kode_dari(r, realm)
        t = tukar_kode(realm, code, verifier) if code else None
        typ = klaim(t.json()["refresh_token"]).get("typ") if t is not None and t.status == 200 else None
        hasil_off = f"login berjalan, typ refresh={typ}"
        tanpa_offline = typ != "Offline"
    else:
        hasil_off = f"ditolak endpoint otorisasi: HTTP {r.status} error={q.get('error')}"
        tanpa_offline = kode_dari(r, realm) is None
    print(f"  INFO [{realm}] B7a scope offline_access ke klien BFF: {hasil_off}")
    periksa(tanpa_offline, f"[{realm}] B7a: permintaan scope offline_access ke klien BFF tidak menerbitkan token offline", hasil_off)
    # Sesi kedua di peramban sendiri (cookie lama).
    b_lama, verifier, r = mulai(realm)
    r = kirim_password(b_lama, r, u.email, u.password)
    r = kirim_f2(realm, b_lama, r, OTP_KODE)
    code = kode_dari(r, realm)
    t2 = tukar_kode(realm, code, verifier) if code else None
    tok2 = t2.json() if t2 is not None and t2.status == 200 else None
    if not periksa(tok2 is not None, f"[{realm}] B7a: login kedua (peramban sendiri, cookie lama) berhasil"):
        return
    efektif = sorted(x["name"] for x in ADMIN.get(f"{realm}/users/{u.id}/role-mappings/realm/composite"))
    periksa("offline_access" not in efektif, f"[{realm}] B7a: pengguna HR tidak memegang peran offline_access (syarat token offline, SRC-1890)",
            str(efektif))
    periksa(len(ADMIN.get(f"{realm}/users/{u.id}/sessions")) >= 2, f"[{realm}] B7a: dua sesi online sebelum reset")
    sebelum_reset_ms = int(time.time() * 1000)

    hasil = reset_wa_kontrak(realm, tok_w, u.id, niat, kontrak)
    periksa(hasil["urutan"] == kontrak["urutan_reset"], f"[{realm}] B7a: urutan panggilan worker = kontrak urutan_reset",
            str(hasil["urutan"]))
    periksa(hasil["put"] == 204 and hasil["hapus_kode"] == [204] and hasil["logout"] == 204,
            f"[{realm}] B7a: PUT daftar izin, DELETE kode pemulihan, dan logout dengan token worker diterima (204)",
            f"put={hasil['put']} hapus={hasil['hapus_kode']} logout={hasil['logout']}")
    periksa(len(hasil["sesi_sebelum_logout"]) >= 2, f"[{realm}] B7a: GET sesi sesudah PUT melihat sesi yang akan dicabut",
            str(len(hasil["sesi_sebelum_logout"])))
    periksa(hasil["sesi_sesudah"] == [], f"[{realm}] B7a: GET sesi sesudah logout kosong", str(hasil["sesi_sesudah"]))
    awal, akhir = hasil["awal"] or {}, hasil["akhir"] or {}
    beda = selisih_reset(kontrak, awal, akhir, niat)
    periksa(beda == [], f"[{realm}] B7a: diff penuh kontrak lulus (hanya atribut nomor, penanda niat, aksi, notBefore yang berubah)",
            str(beda))
    print(f"  INFO [{realm}] B7a firstName/lastName: sebelum={[x for x in ('firstName', 'lastName') if x in awal]} "
          f"sesudah={[x for x in ('firstName', 'lastName') if x in akhir]}; atribut mentah GET awal memuat "
          f"{sorted(x for x in (awal.get('attributes') or {}) if x in ('firstName', 'lastName'))}; "
          f"notBefore berubah={awal.get('notBefore') != akhir.get('notBefore')}")
    a1 = akhir.get("attributes") or {}
    periksa(akhir.get("email") == u.email and akhir.get("enabled") is True and a1.get("rs_intent_id") == [niat_pembuat]
            and (not ada_terikat or a1.get("rs_wa_recovery_bound_at") == [terikat]) and not akhir.get("requiredActions")
            and "rs_wa_phone" not in a1 and "rs_wa_phone_pending" not in a1 and a1.get("rs_wa_reset_pending") == [niat],
            f"[{realm}] B7a: email, enabled, rs_intent_id, rs_wa_recovery_bound_at utuh; nomor hilang; penanda = niat; aksi pengguna kosong",
            str(sorted(a1)))
    if not ada_terikat:
        print(f"  INFO [{realm}] B7a: rs_wa_recovery_bound_at tidak dipasang (tanpa KC_CHECK_PG_CONTAINER); keutuhannya tidak diperiksa")

    # Sesi offline kosong di semua klien; refresh token lama ditolak; cookie lama kembali ke formulir password.
    offline = {kl["clientId"]: len(ADMIN.get(f"{realm}/users/{u.id}/offline-sessions/{kl['id']}"))
               for kl in ADMIN.get(f"{realm}/clients")}
    periksa(all(n == 0 for n in offline.values()), f"[{realm}] B7a: sesi offline pengguna kosong di semua klien",
            str({c: n for c, n in offline.items() if n}))
    periksa(segarkan(realm, tok1["refresh_token"]).status == 400 and segarkan(realm, tok2["refresh_token"]).status == 400,
            f"[{realm}] B7a: refresh token lama (dua sesi) ditolak")
    _, _, r = mulai(realm, browser=b_lama)
    r = ikuti(b_lama, r)
    periksa(kode_dari(r, realm) is None and k.Page(r.body).form("kc-form-login") is not None,
            f"[{realm}] B7a: cookie lama kembali ke formulir password, tanpa code=", f"HTTP {r.status}")
    jenis = sorted(c.get("type") for c in ADMIN.get(f"{realm}/users/{u.id}/credentials"))
    periksa("recovery-authn-codes" not in jenis and "password" in jenis,
            f"[{realm}] B7a: kode pemulihan lama terhapus, password tetap", str(jenis))

    # Login password-saja saat pemulihan menunggu (tanpa nomor, penanda niat terpasang): ditolak gerbang KEPUTUSAN-762
    # seperti password salah (formulir password, pesan seragam), tanpa kode WhatsApp dan tanpa kode pemulihan. Run
    # parsial pertama mengharapkan halaman penjaga 403; itu perilaku cookie SSO (penjaga akun), bukan login segar.
    b, _, r = mulai(realm)
    r = kirim_password(b, r, u.email, u.password)
    print(f"  INFO [{realm}] B7a login password saat pemulihan menunggu: HTTP {r.status}, pesan={pesan_galat(r)!r}")
    periksa(kode_dari(r, realm) is None and k.Page(r.body).form("kc-rs-wa-otp-form") is None
            and k.Page(r.body).form("kc-recovery-code-login-form") is None
            and k.Page(r.body).form("kc-form-login") is not None and pesan_galat(r) == PESAN_SERAGAM,
            f"[{realm}] B7a: login password-saja saat pemulihan menunggu ditolak gerbang (pesan seragam), tanpa faktor kedua",
            f"HTTP {r.status} {pesan_galat(r)!r}")
    periksa(kirim_kode_pemulihan(b, r, u.recovery[0]) is None, f"[{realm}] B7a: kode pemulihan lama tidak dapat dipakai")

    # §2.6 butir 1: apakah logout admin memancarkan event LOGOUT per sesi (pengamatan).
    ev = [e for e in (ADMIN.get(f"{realm}/events?user={u.id}&type=LOGOUT&max=50") or []) if e.get("time", 0) >= sebelum_reset_ms]
    print(f"  INFO [{realm}] B7a §2.6 butir 1: event LOGOUT sesudah logout admin = {len(ev)} (sesi dicabut {len(hasil['sesi_sebelum_logout'])})")

    # Reset kedua dengan niat lain saat pemulihan menunggu: GET token worker melihat penanda niat pertama, sehingga
    # aturan KEPUTUSAN-1051 (rs_wa_reset_pending berisi niat lain yang belum final) menolak tanpa panggilan tulis.
    r = k.request("GET", f"{BASE}/admin/realms/{realm}/users/{u.id}", headers=h)
    penanda = ((r.json() if r.status == 200 else {}).get("attributes") or {}).get("rs_wa_reset_pending")
    niat_lain = str(uuid.uuid4())
    periksa(penanda == [niat] and penanda != [niat_lain],
            f"[{realm}] B7a: reset kedua dengan niat lain saat menunggu: worker membaca penanda niat pertama (konflik, ditolak tanpa tulis)",
            str(penanda == [niat]))

    # Tautan reenroll kedaluwarsa (lifespan 1 detik) ditolak.
    _, link_basi = tautan_aksi(realm, u.id, [ENROLL], lifespan=1)
    if periksa(link_basi is not None, f"[{realm}] B7a: tautan reenroll berumur 1 detik terkirim"):
        time.sleep(3)
        r = buka_tautan(k.Browser(BASE), link_basi)
        periksa(langkah_enroll(r) is None and kode_dari(r, realm) is None,
                f"[{realm}] B7a: tautan reenroll kedaluwarsa ditolak (tanpa formulir enroll)", f"HTTP {r.status}")

    # Tautan reenroll dari token worker: [rs-wa-enroll] 86400 detik, password saat ini wajib, nomor baru terikat.
    sebelum = daftar_email()
    r = k.request("PUT", f"{BASE}/admin/realms/{realm}/users/{u.id}/execute-actions-email?lifespan=86400", headers=h, data=[ENROLL])
    periksa(r.status == 204, f"[{realm}] B7a: worker mengirim email reenroll [rs-wa-enroll] 86400 detik (204)", f"HTTP {r.status}")
    _, raw = baca_email(sebelum)
    link = tautan_atur_ulang(raw) if raw else None
    if not periksa(link is not None, f"[{realm}] B7a: email reenroll memuat tautan token aksi"):
        return
    b = k.Browser(BASE)
    r = buka_tautan(b, link)
    periksa(langkah_enroll(r) == "password", f"[{realm}] B7a: tautan reenroll menuntut password saat ini (mode pemulihan)")
    r = kirim_enroll(b, r, {"password": u.password})
    periksa(langkah_enroll(r) == "input", f"[{realm}] B7a: password saat ini benar membuka isian nomor baru")
    baru = nomor_uji()
    r = kirim_enroll(b, r, {"send": "1", "phone": baru})
    r = kirim_enroll(b, r, {"otp": OTP_KODE})
    a = ADMIN.get(f"{realm}/users/{u.id}").get("attributes") or {}
    periksa(a.get("rs_wa_phone") == [baru] and "rs_wa_reset_pending" not in a,
            f"[{realm}] B7a: nomor baru terikat dan penanda pemulihan dihapus provider", str(sorted(a)))
    r = buka_tautan(k.Browser(BASE), link)
    periksa(langkah_enroll(r) is None and kode_dari(r, realm) is None,
            f"[{realm}] B7a: tautan reenroll yang sudah dipakai ditolak", f"HTTP {r.status}")
    u.nomor = baru
    b, verifier, r = mulai(realm)
    r = kirim_password(b, r, u.email, u.password)
    r = kirim_f2(realm, b, r, OTP_KODE)
    if k.Page(r.body).form("kc-recovery-codes-settings-form") is not None:
        r = simpan_kode_pemulihan(b, r, u)
    amr = amr_dari(realm, r, verifier)
    periksa(amr is not None and "wa_otp" in amr, f"[{realm}] B7a: login sesudah reenroll memuat amr wa_otp", str(amr))

    # S-2: reset pengguna terkunci sementara tidak mengubah penghitung brute force.
    kunci = user_wa(realm, "b7a-kunci")
    for _ in range(5):
        b, _, r = mulai(realm)
        kirim_password(b, r, kunci.email, "Salah-" + secrets.token_hex(6))
    bf0 = percobaan_gagal(realm, kunci.id)
    if periksa(bf0.get("disabled") is True and bf0.get("numFailures") == 5, f"[{realm}] B7a: pengguna uji terkunci sementara", str(bf0)):
        hk = reset_wa_kontrak(realm, tok_w, kunci.id, str(uuid.uuid4()), kontrak)
        bf1 = percobaan_gagal(realm, kunci.id)
        periksa(hk["put"] == 204 and bf1.get("numFailures") == bf0.get("numFailures")
                and bf1.get("numTemporaryLockouts") == bf0.get("numTemporaryLockouts") and bf1.get("disabled") is True,
                f"[{realm}] B7a: reset pengguna terkunci sementara: numFailures dan numTemporaryLockouts tidak berubah, tetap terkunci",
                f"sebelum={bf0} sesudah={bf1}")


def jalankan(nama, fungsi, *args):
    """Satu skenario; galat tak terduga dihitung GAGAL tanpa menghentikan skenario lain."""
    try:
        return fungsi(*args)
    except Exception as e:  # noqa: BLE001 (test: semua galat harus terlihat sebagai GAGAL)
        periksa(False, f"{nama} berjalan sampai selesai", f"{type(e).__name__}: {e}")
        return None


# Run parsial untuk varian merah (rancangan TD-204 §3.6): nama fungsi skenario realm korporat (atau realm
# KC_CHECK_SKENARIO_REALM) dipisah koma. Run parsial
# TIDAK PERNAH hijau (selalu keluar 1); hanya untuk membaca asersi mana yang merah. keycloak-check.sh dan verify tidak
# menyetelnya.
SKENARIO_PARSIAL = [x.strip() for x in (os.environ.get("KC_CHECK_SKENARIO") or "").split(",") if x.strip()]


def main_parsial():
    # Bawaan korporat; KC_CHECK_SKENARIO_REALM memilih realm lain (mis. pasien untuk cek_pekerja_idp, TD-1920).
    realm = os.environ.get("KC_CHECK_SKENARIO_REALM") or "korporat"
    asli = smtp_ke_penangkap(realm) if WA_AKTIF else None
    try:
        for nama in SKENARIO_PARSIAL:
            fungsi = globals().get(nama)
            if not (nama.startswith("cek_") and callable(fungsi)):
                periksa(False, f"skenario parsial dikenal: {nama}")
                continue
            jalankan(f"[{realm}] {nama}", fungsi, realm)
    finally:
        pulihkan_smtp(realm, asli)
        for realm_, uid in USER_UJI:
            ADMIN.call("DELETE", f"{realm_}/users/{uid}")
    print(f"keycloak-check (PARSIAL {SKENARIO_PARSIAL}): {LULUS} lulus, {GAGAL} gagal; run parsial tidak pernah dinyatakan hijau")
    return 1


def main():
    r = k.request("GET", BASE + "/realms/master")
    if r.status != 200:
        print(f"Keycloak tidak siap di {BASE}: HTTP {r.status}", file=sys.stderr)
        return 1
    if SKENARIO_PARSIAL:
        return main_parsial()
    if WA_MODE == "reverse":
        return main_reverse()
    try:
        for realm in ("pasien", "admin", "korporat", "nakes"):
            r = k.request("GET", f"{BASE}/realms/{realm}")
            if not periksa(r.status == 200, f"[{realm}] realm ada"):
                continue
            jalankan(f"[{realm}] konfigurasi", cek_konfigurasi, realm)
            jalankan(f"[{realm}] drift", cek_drift, realm)
            jalankan(f"[{realm}] pembaca event", cek_pembaca_event, realm)
            jalankan(f"[{realm}] pengelola pengguna admin", cek_pengelola_admin, realm)
            jalankan(f"[{realm}] worker IdP", cek_pekerja_idp, realm)
            jalankan(f"[{realm}] undangan HR", cek_undangan_hr, realm)
            print(f"== [{realm}] pendaftaran, PKCE")
            jalankan(f"[{realm}] pendaftaran mati", cek_pendaftaran_mati, realm)
            jalankan(f"[{realm}] PKCE wajib", cek_pkce_wajib, realm)
            if KLIEN[realm]["client_id"] in POST_LOGOUT:
                jalankan(f"[{realm}] logout aplikasi", cek_logout_aplikasi, realm)
            wa = realm in REALM_WA
            # Mode compose: email skenario kode WhatsApp (tautan aktivasi, pemulihan, pemberitahuan) ditangkap penangkap
            # SMTP selama blok ini; mode ephemeral tetap lewat relay email sungguhan (smtp_ke_penangkap = None).
            asli_smtp_wa = smtp_ke_penangkap(realm) if wa and WA_AKTIF else None
            try:
                jalankan_skenario_login(realm, wa)
            finally:
                pulihkan_smtp(realm, asli_smtp_wa)
        jalankan("[uji] pasca-kunci", cek_pasca_kunci)
    finally:
        for realm, uid in USER_UJI:
            ADMIN.call("DELETE", f"{realm}/users/{uid}")
    print(f"keycloak-check: {LULUS} lulus, {GAGAL} gagal")
    if LULUS < MIN_LULUS:
        print(f"keycloak-check: jumlah lulus {LULUS} di bawah batas bawah mode ini ({MIN_LULUS}); ada skenario yang tidak berjalan",
              file=sys.stderr)
        return 1
    return 0 if GAGAL == 0 and LULUS > 0 else 1


def jalankan_skenario_login(realm, wa):
    """Skenario login, faktor kedua, email, tema, dan penguncian satu realm (bagian main)."""
    if wa and not WA_AKTIF:
        print(f"== [{realm}] skenario login (kode WhatsApp) butuh otp-relay (mode ephemeral, atau compose profil otp)")
        user = None
    else:
        user = jalankan(f"[{realm}] MFA dan token", cek_mfa_dan_token, realm)
    if user is not None:
        jalankan(f"[{realm}] grant password", cek_grant_password, realm, user)
        jalankan(f"[{realm}] konsol akun", cek_konsol_akun, realm, user)
        if INGAT_PERANGKAT[realm]:
            # Korporat: user baru per skenario (batas relay 5 kirim kode per akun per 15 menit).
            jalankan(f"[{realm}] ingat perangkat", cek_ingat_perangkat, realm, user_mfa(realm, "ingat") if wa else user)
        else:
            jalankan(f"[{realm}] rememberMe mati", cek_ingat_perangkat_mati, realm)
        jalankan(f"[{realm}] kode pemulihan", cek_kode_pemulihan, realm, user_mfa(realm, "rc") if wa else user)
        jalankan(f"[{realm}] atur ulang password", cek_atur_ulang_tidak_melewati_otp, realm, user_mfa(realm, "reset") if wa else user)
        if realm in UBAH_PASSWORD_AIA:
            jalankan(f"[{realm}] ubah password saat login", cek_ubah_password_saat_login, realm)
            jalankan(f"[{realm}] pilihan ubah password", cek_ubah_password_pilihan, realm)
    elif not (wa and not WA_AKTIF):
        periksa(False, f"[{realm}] skenario kode pemulihan dan atur ulang password dijalankan",
                "butuh user MFA dari skenario sebelumnya")
    if not (wa and not WA_AKTIF):
        jalankan(f"[{realm}] verifikasi email dulu", cek_verifikasi_email_dulu, realm)
    if EMAIL_MODE == "relay":
        jalankan(f"[{realm}] relay email", cek_relay_email, realm)
    else:
        print(f"== [{realm}] relay email end-to-end: hanya mode ephemeral (mode ini memakai penangkap SMTP)")
    jalankan(f"[{realm}] Argon2 dan kebijakan password", cek_argon2_dan_kebijakan, realm)
    jalankan(f"[{realm}] tema login", cek_tema, realm)
    jalankan(f"[{realm}] penguncian dan pesan", cek_penguncian_dan_pesan, realm)
    if not wa:
        jalankan(f"[{realm}] tema MFA", cek_halaman_mfa_tema, realm)
        jalankan(f"[{realm}] OTP salah dikunci", cek_otp_dan_kode_pemulihan_salah_dikunci, realm)
        jalankan(f"[{realm}] batal pendaftaran TOTP", cek_batal_pendaftaran_totp, realm)
    elif WA_AKTIF:
        # A32-T6: TOTP dimatikan di korporat (pendaftaran TOTP tidak ada lagi); pengganti WhatsApp di bawah.
        jalankan(f"[{realm}] tema kode WhatsApp", cek_halaman_wa_tema, realm)
        jalankan(f"[{realm}] kode pemulihan salah dikunci", cek_otp_dan_kode_pemulihan_salah_dikunci, realm)
        jalankan(f"[{realm}] kode WhatsApp", cek_wa_otp, realm)
        jalankan(f"[{realm}] pendaftaran nomor WhatsApp", cek_wa_enroll, realm)
        jalankan(f"[{realm}] amr dan autentikasi ulang", cek_amr_dan_autentikasi_ulang, realm)
        jalankan(f"[{realm}] penjaga akun dan R1", cek_penjaga_akun, realm)
        jalankan(f"[{realm}] R6 autentikasi ulang kc_action", cek_r6_autentikasi_ulang, realm)
        jalankan(f"[{realm}] direct grant ditolak", cek_direct_grant_wa, realm)
        jalankan(f"[{realm}] TD-204 urutan faktor kedua", cek_urutan_faktor, realm)
        jalankan(f"[{realm}] A32-T14 B7a reset faktor WhatsApp dengan token worker", cek_reset_wa_pekerja, realm)
    else:
        print(f"== [{realm}] kode WhatsApp, rs-wa-enroll, penjaga akun, R6: butuh otp-relay (mode ephemeral, atau compose profil otp)")


if __name__ == "__main__":
    sys.exit(main())
