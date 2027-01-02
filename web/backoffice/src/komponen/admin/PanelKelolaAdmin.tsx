"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, Checkbox, TextField, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useMemo, useState, type SyntheticEvent } from "react";
import { buatKlienAdmin, type Gagal, type KlienAdmin } from "../../lib/admin/klien.ts";
import {
  APLIKASI_ADMIN,
  LABEL_STATUS_ADMIN,
  SUB_PERAN_ADMIN,
  bisaBatalkanUndangan,
  catatanPemberitahuan,
  labelAplikasi,
  labelSubPeran,
  perluNik,
  periksaPerubahan,
  type AkunAdmin,
  type GalatForm,
  type KodeSubPeran,
} from "../../lib/admin/model.ts";
import { Halaman } from "../Halaman.tsx";
import { DialogBatalkanUndangan, DialogNonaktifkanAdmin, DialogTambahAdmin, DialogUbahAplikasi } from "./DialogAkunAdmin.tsx";
import { PesanGalat } from "../PesanGalat.tsx";
import type { GalatTampil } from "../../lib/sesi.ts";

export interface PanelKelolaAdminProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienAdmin;
}

type Muat = { readonly s: "memuat" } | { readonly s: "siap"; readonly akun: readonly AkunAdmin[] } | { readonly s: "gagal"; readonly g: Gagal };

const NADA_STATUS = {
  pending_provisioning: "info",
  pending_activation: "warning",
  active: "success",
  inactive: "neutral",
  invitation_cancelled: "neutral",
} as const;

/** Keterangan pengganti tombol untuk baris tanpa aksi. */
function tanpaAksi(a: AkunAdmin): string | null {
  if (a.is_self) return "Akun Anda";
  if (a.status === "inactive") return "Nonaktif";
  if (a.status === "invitation_cancelled") return "Sedang dihapus";
  return null;
}

/** Layar tanpa data saat API menjawab 403 (bukan Super Admin, US-208): tidak ada daftar yang tampil. */
function TanpaAkses() {
  return (
    <Halaman judul="Kelola admin">
      <Alert variant="warning" title="Tidak ada akses">
        Akun Anda bukan Super Admin, jadi tidak dapat mengelola akun admin.
      </Alert>
    </Halaman>
  );
}

function FormUbah({
  akun,
  klien,
  onSelesai,
  onBatal,
}: {
  akun: AkunAdmin;
  klien: KlienAdmin;
  onSelesai: (pesan: string) => void;
  onBatal: () => void;
}) {
  const [dipilih, setDipilih] = useState<readonly KodeSubPeran[]>(akun.sub_roles);
  const [nik, setNik] = useState("");
  const [galat, setGalat] = useState<GalatForm>({});
  const [galatServer, setGalatServer] = useState<GalatTampil | null>(null);
  const [kirim, setKirim] = useState(false);
  const butuhNik = perluNik(akun.sub_roles, dipilih);
  const catatan = catatanPemberitahuan(akun.sub_roles, dipilih);

  const alih = (kode: KodeSubPeran, nyala: boolean) => {
    setDipilih((d) => (nyala ? [...d.filter((k) => k !== kode), kode] : d.filter((k) => k !== kode)));
    setGalat({});
    setGalatServer(null);
  };

  const simpan = async (e: SyntheticEvent) => {
    e.preventDefault();
    const g = periksaPerubahan(akun.sub_roles, dipilih, nik);
    setGalat(g);
    if (g.subPeran !== undefined || g.nik !== undefined) return;
    setKirim(true);
    setGalatServer(null);
    const r = await klien.ubahSubPeran(akun.account_id, dipilih, butuhNik ? nik : undefined);
    setKirim(false);
    // NIK tidak disimpan di state setelah dikirim (bukan untuk ditampilkan ulang).
    setNik("");
    if (r.ok) {
      onSelesai(`Sub-peran ${akun.full_name} diperbarui.`);
      return;
    }
    // Galat isian dari server (422 `staff_nik`, `sub_roles`) tampil di bawah isiannya; galat lain lewat `PesanGalat` (bo35).
    // Isian NIK hanya dirender bila `butuhNik`; galat `staff_nik` untuk isian yang tidak tampil (data layar basi) lewat `PesanGalat` (review bo36).
    const nikServer = r.isian?.["staff_nik"];
    const subPeranServer = r.isian?.["sub_roles"];
    if ((nikServer !== undefined && !butuhNik) || (nikServer === undefined && subPeranServer === undefined)) setGalatServer(r);
    else setGalat({ ...(subPeranServer === undefined ? {} : { subPeran: subPeranServer }), ...(nikServer === undefined ? {} : { nik: nikServer }) });
  };

  return (
    <form onSubmit={(e) => void simpan(e)} noValidate aria-label={`Ubah sub-peran ${akun.full_name}`} className="bo-form">
      <fieldset className="bo-fieldset">
        <legend>Sub-peran {akun.full_name}</legend>
        {SUB_PERAN_ADMIN.map((s) => (
          <Checkbox
            key={s.kode}
            label={s.label}
            checked={dipilih.includes(s.kode)}
            onChange={(e) => {
              alih(s.kode, e.target.checked);
            }}
            disabled={kirim}
          />
        ))}
        {galat.subPeran === undefined ? null : (
          <p role="alert" className="rs-field__error">
            <span aria-hidden="true" className="rs-field__error-icon">
              !
            </span>
            <span>{galat.subPeran}</span>
          </p>
        )}
      </fieldset>
      {catatan === undefined ? null : <p className="bo-kecil bo-bantu">{catatan}</p>}
      {butuhNik ? (
        <TextField
          label="NIK staf (16 digit)"
          hint="Wajib untuk Verifikator, dipakai agar Verifikator tidak memutuskan pengajuan identitasnya sendiri. Tidak ditampilkan lagi setelah disimpan."
          type="password"
          inputMode="numeric"
          autoComplete="off"
          value={nik}
          maxLength={16}
          disabled={kirim}
          onChange={(e) => {
            setNik(e.target.value);
          }}
          {...(galat.nik === undefined ? {} : { error: galat.nik })}
        />
      ) : null}
      {galatServer === null ? null : (
        <Alert variant="danger" title="Sub-peran tidak diubah">
          <PesanGalat galat={galatServer} />
        </Alert>
      )}
      <div className="bo-aksi">
        <Button type="submit" disabled={kirim}>
          {kirim ? "Menyimpan..." : "Simpan"}
        </Button>
        <Button type="button" variant="secondary" onClick={onBatal} disabled={kirim}>
          Batal
        </Button>
      </div>
    </form>
  );
}

/**
 * Layar kelola admin (US-208, F1-T67), hanya Super Admin: daftar akun admin Ruang Sehat dan ganti sub-peran.
 * Aturan (akun sendiri, Super Admin/Auditor terakhir, pemisahan tugas Auditor) ditegakkan API; layar menampilkan
 * pesannya. Tambah admin dan nonaktifkan akun (US-208 AC1, AC2, AC5) mencatat niat untuk worker IdP (TD-102): akun
 * baru tampil "Undangan diproses" sampai pengguna Keycloak dan email undangannya siap. Undangan yang belum diterima dapat
 * dibatalkan (TD-653): tautan undangan tidak berlaku, sub-peran dicabut, baris hilang setelah worker IdP selesai.
 */
export function PanelKelolaAdmin({ csrfToken, klien }: PanelKelolaAdminProps) {
  const api = useMemo(() => klien ?? buatKlienAdmin(csrfToken), [klien, csrfToken]);
  const [muat, setMuat] = useState<Muat>({ s: "memuat" });
  const [ubah, setUbah] = useState<string | null>(null);
  const [pesan, setPesan] = useState<string | null>(null);
  const [tambah, setTambah] = useState(false);
  const [nonaktif, setNonaktif] = useState<AkunAdmin | null>(null);
  const [batalUndangan, setBatalUndangan] = useState<AkunAdmin | null>(null);
  const [ubahAplikasi, setUbahAplikasi] = useState<AkunAdmin | null>(null);

  const ambil = useCallback(async () => {
    const r = await api.daftar();
    setMuat(r.ok ? { s: "siap", akun: r.data } : { s: "gagal", g: r });
  }, [api]);

  useEffect(() => {
    void ambil();
  }, [ambil]);

  const selesai = (p: string) => {
    setTambah(false);
    setNonaktif(null);
    setBatalUndangan(null);
    setUbahAplikasi(null);
    setUbah(null);
    setPesan(p);
    void ambil();
  };

  if (muat.s === "gagal" && muat.g.status === 403 && muat.g.kode !== RC.csrfDitolak) return <TanpaAkses />;

  return (
    <Halaman
      judul="Kelola admin"
      bantu={
        <>
          Undang admin baru, atur sub-peran dan aplikasi Back Office-nya, nonaktifkan akunnya, atau batalkan undangan
          yang belum diterima.
          Perubahan langsung berlaku dan dicatat di audit log. Anda tidak dapat mengubah atau menonaktifkan akun Anda
          sendiri.
        </>
      }
      samping={
        muat.s === "siap" ? (
          <Button
            onClick={() => {
              setPesan(null);
              setTambah(true);
            }}
          >
            Tambah admin
          </Button>
        ) : null
      }
    >
      {pesan === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {pesan}
        </Alert>
      )}
      {muat.s === "memuat" ? <p role="status">Memuat daftar admin...</p> : null}
      {muat.s === "gagal" ? (
        <Alert variant="danger" title="Daftar admin tidak dapat dimuat">
          <div>
            <PesanGalat galat={muat.g} />
          </div>
          <Button
            variant="secondary"
            onClick={() => {
              setMuat({ s: "memuat" });
              void ambil();
            }}
          >
            Coba lagi
          </Button>
        </Alert>
      ) : null}
      {muat.s === "siap" ? (
        <Card>
          <div className="bo-tabel-bungkus">
            <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah">
              <caption className="bo-sr">Akun admin Ruang Sehat</caption>
              <thead>
                <tr>
                  <th scope="col">Nama</th>
                  <th scope="col" className="rs-kol-lebar">
                    Email
                  </th>
                  <th scope="col">Status</th>
                  <th scope="col" className="rs-kol-lebar">
                    Sub-peran
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Aplikasi
                  </th>
                  <th scope="col">Aksi</th>
                </tr>
              </thead>
              <tbody>
                {muat.akun.map((a) => (
                  <tr key={a.account_id}>
                    <td className="rs-sel-utama">
                      {a.full_name}
                      {a.is_self ? " (Anda)" : ""}
                      <RingkasPonsel
                        butir={[
                          { label: "Email", nilai: a.email, penuh: true },
                          { label: "Sub-peran", nilai: a.sub_roles.length === 0 ? "-" : a.sub_roles.map(labelSubPeran).join(", "), penuh: true },
                          {
                            label: "Aplikasi",
                            penuh: true,
                            nilai:
                              a.apps.length === 0
                                ? "-"
                                : APLIKASI_ADMIN.every((x) => a.apps.includes(x.kode))
                                  ? "Semua aplikasi"
                                  : a.apps.map(labelAplikasi).join(", "),
                          },
                        ]}
                      />
                    </td>
                    <td className="rs-kol-lebar">{a.email}</td>
                    <td className="rs-sel-status">
                      <Badge tone={NADA_STATUS[a.status]}>{LABEL_STATUS_ADMIN[a.status]}</Badge>
                    </td>
                    <td className="rs-kol-lebar">{a.sub_roles.length === 0 ? "-" : a.sub_roles.map(labelSubPeran).join(", ")}</td>
                    <td className="rs-kol-lebar">
                      {a.apps.length === 0 ? (
                        "-"
                      ) : (
                        <ul className="bo-daftar-aplikasi" aria-label={`Aplikasi ${a.full_name}`}>
                          {/* Keenam aplikasi diringkas satu label supaya baris tetap ringkas (CR-063). */}
                          {APLIKASI_ADMIN.every((x) => a.apps.includes(x.kode)) ? (
                            <li className="bo-daftar-aplikasi__semua">Semua aplikasi</li>
                          ) : (
                            a.apps.map((k) => <li key={k}>{labelAplikasi(k)}</li>)
                          )}
                        </ul>
                      )}
                    </td>
                    <td className="rs-sel-aksi">
                      {tanpaAksi(a) !== null ? (
                        <span className="bo-kecil">{tanpaAksi(a)}</span>
                      ) : ubah === a.account_id ? (
                        <FormUbah
                          akun={a}
                          klien={api}
                          onBatal={() => {
                            setUbah(null);
                          }}
                          onSelesai={selesai}
                        />
                      ) : (
                        <div className="bo-aksi">
                          {a.status === "pending_provisioning" ? (
                            <span className="bo-kecil">Menunggu undangan terkirim</span>
                          ) : (
                            <Button
                              variant="secondary"
                              onClick={() => {
                                setPesan(null);
                                setUbah(a.account_id);
                              }}
                              aria-label={`Ubah sub-peran ${a.full_name}`}
                            >
                              Ubah sub-peran
                            </Button>
                          )}
                          {a.status === "pending_provisioning" ? null : (
                            <Button
                              variant="secondary"
                              onClick={() => {
                                setPesan(null);
                                setUbahAplikasi(a);
                              }}
                              aria-label={`Ubah aplikasi ${a.full_name}`}
                            >
                              Ubah aplikasi
                            </Button>
                          )}
                          {bisaBatalkanUndangan(a) ? (
                            <Button
                              variant="text"
                              onClick={() => {
                                setPesan(null);
                                setBatalUndangan(a);
                              }}
                              aria-label={`Batalkan undangan ${a.full_name}`}
                            >
                              Batalkan undangan
                            </Button>
                          ) : (
                            <Button
                              variant="text"
                              onClick={() => {
                                setPesan(null);
                                setNonaktif(a);
                              }}
                              aria-label={`Nonaktifkan ${a.full_name}`}
                            >
                              Nonaktifkan
                            </Button>
                          )}
                        </div>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Card>
      ) : null}
      {tambah ? (
        <DialogTambahAdmin
          klien={api}
          onSelesai={selesai}
          onBatal={() => {
            setTambah(false);
          }}
        />
      ) : null}
      {batalUndangan === null ? null : (
        <DialogBatalkanUndangan
          akun={batalUndangan}
          klien={api}
          onSelesai={selesai}
          onBatal={() => {
            setBatalUndangan(null);
          }}
          onKonflik={() => {
            void ambil();
          }}
        />
      )}
      {ubahAplikasi === null ? null : (
        <DialogUbahAplikasi
          akun={ubahAplikasi}
          klien={api}
          onSelesai={selesai}
          onBatal={() => {
            setUbahAplikasi(null);
          }}
        />
      )}
      {nonaktif === null ? null : (
        <DialogNonaktifkanAdmin
          akun={nonaktif}
          klien={api}
          onSelesai={selesai}
          onBatal={() => {
            setNonaktif(null);
          }}
        />
      )}
    </Halaman>
  );
}
