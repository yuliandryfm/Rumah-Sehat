"use client";

import { Alert, Badge, Button, FileInput, TextField, RingkasPonsel } from "@rs/ui";
import { useId, useState, type SyntheticEvent } from "react";
import type { Gagal, KlienDataPerusahaan } from "../../lib/data-perusahaan/klien.ts";
import {
  ALASAN_PENETAPAN,
  LABEL_ALASAN_PENETAPAN,
  bisaDitetapkan,
  nibSah,
  type AlasanPenetapan,
  type DaftarHr,
  type PerusahaanRingkas,
} from "../../lib/data-perusahaan/model.ts";
import { LABEL_STATUS_PERUSAHAAN } from "../../lib/perusahaan/model.ts";
import { PesanGalat } from "../PesanGalat.tsx";

/** Salinan objek tanpa satu kunci (untuk membersihkan galat per isian). */
function tanpa<T extends object>(o: T, k: keyof T): T {
  return Object.fromEntries(Object.entries(o).filter(([kunci]) => kunci !== k)) as T;
}

const JENIS_BUKTI = ".jpg,.jpeg,.png,.pdf,image/jpeg,image/png,application/pdf";
const JENIS_DITERIMA = ["image/jpeg", "image/png", "application/pdf"];
const BATAS_FOTO = 5_242_880;
const BATAS_PDF = 10_485_760;

function periksaBukti(f: File | null): string | null {
  if (f === null) return "Pilih berkas bukti kewenangan (JPG, PNG, atau PDF).";
  if (!JENIS_DITERIMA.includes(f.type)) return "Jenis berkas tidak didukung. Unggah JPG, PNG, atau PDF.";
  if (f.size <= 0) return "Berkas kosong. Pilih berkas lain.";
  if (f.type === "application/pdf" ? f.size > BATAS_PDF : f.size > BATAS_FOTO) {
    return "Ukuran berkas melebihi batas. Foto JPG atau PNG paling besar 5 MiB, PDF paling besar 10 MiB.";
  }
  return null;
}

/**
 * Penetapan Super Admin HR oleh Verifikator (jawaban pemilik Q3 KEPUTUSAN-1599): bila Super Admin HR terakhir tidak dapat
 * dihubungi, Verifikator memeriksa bukti kewenangan lalu menetapkan HR perusahaan sebagai Super Admin. Langkah: cari
 * perusahaan dengan NIB persis, pilih HR aktif (email tersamar), pilih alasan, unggah bukti, tetapkan. Super Admin lama
 * tidak diturunkan. Dicatat audit dan semua HR aktif menerima email (server).
 */
export function FormTetapkanSuperAdmin({
  api,
  onBatal,
  onSelesai,
}: {
  readonly api: KlienDataPerusahaan;
  readonly onBatal: () => void;
  readonly onSelesai: (namaHr: string) => void;
}) {
  const uid = useId();
  const [nib, setNib] = useState("");
  const [galatNib, setGalatNib] = useState<string | null>(null);
  const [hasil, setHasil] = useState<readonly PerusahaanRingkas[] | null>(null);
  const [daftar, setDaftar] = useState<DaftarHr | null>(null);
  const [anggota, setAnggota] = useState("");
  const [alasan, setAlasan] = useState<AlasanPenetapan | "">("");
  const [bukti, setBukti] = useState<File | null>(null);
  const [galatIsian, setGalatIsian] = useState<Record<string, string>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const cari = async (e: SyntheticEvent) => {
    e.preventDefault();
    setGalat(null);
    setDaftar(null);
    setHasil(null);
    if (!nibSah(nib)) {
      setGalatNib("NIB terdiri dari 13 angka.");
      return;
    }
    setGalatNib(null);
    setSibuk(true);
    const h = await api.cariPerusahaan(nib);
    setSibuk(false);
    if (h.ok) setHasil(h.data);
    else setGalat(h);
  };

  const pilihPerusahaan = async (id: string) => {
    setGalat(null);
    setSibuk(true);
    const h = await api.daftarHr(id);
    setSibuk(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setDaftar(h.data);
    setAnggota("");
    setAlasan("");
    setBukti(null);
    setGalatIsian({});
  };

  const tetapkan = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (daftar === null || sibuk) return;
    setGalat(null);
    const g: Record<string, string> = {};
    if (anggota === "") g["anggota"] = "Pilih HR yang akan ditetapkan.";
    if (alasan === "") g["alasan"] = "Pilih alasan penetapan.";
    const gb = periksaBukti(bukti);
    if (gb !== null) g["bukti"] = gb;
    setGalatIsian(g);
    if (Object.keys(g).length > 0 || bukti === null || alasan === "") return;
    setSibuk(true);
    const h = await api.tetapkan(daftar.company.corporate_client_id, anggota, alasan, bukti);
    setSibuk(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    onSelesai(daftar.members.find((m) => m.corporate_member_id === anggota)?.display_name ?? "");
  };

  const galatAnggota = galatIsian["anggota"];
  const galatAlasan = galatIsian["alasan"];
  const galatBukti = galatIsian["bukti"];

  return (
    <div className="bo-form bo-form-sempit">
      <h2>Tetapkan Super Admin HR</h2>
      <p className="bo-bantu">
        Untuk perusahaan yang Super Admin HR terakhirnya tidak dapat dihubungi. Periksa dulu bukti kewenangan: surat
        penunjukan atau kuasa dari direksi yang menyebut nama HR tersebut, nama badan usaha cocok dengan NIB. Super Admin
        lama tidak diturunkan. Penetapan dicatat di jejak audit dan semua HR aktif perusahaan menerima email.
      </p>
      <form className="bo-form" aria-label="Cari perusahaan" noValidate onSubmit={(e) => void cari(e)}>
        <TextField
          label="NIB perusahaan"
          name="nib"
          inputMode="numeric"
          autoComplete="off"
          maxLength={13}
          hint="13 angka, persis seperti tercatat."
          value={nib}
          {...(galatNib === null ? {} : { error: galatNib })}
          onChange={(e) => {
            setNib(e.target.value);
            setGalatNib(null);
          }}
        />
        <div className="bo-aksi">
          <Button type="submit" variant="secondary" loading={sibuk && daftar === null}>
            Cari perusahaan
          </Button>
          <Button type="button" variant="text" onClick={onBatal}>
            Batal
          </Button>
        </div>
      </form>
      {galat === null ? null : (
        <Alert variant="danger" title="Tindakan gagal">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {hasil === null || daftar !== null ? null : hasil.length === 0 ? (
        <Alert variant="info" title="Perusahaan tidak ditemukan">
          Tidak ada perusahaan dengan NIB itu. Periksa kembali NIB pada dokumen pemohon.
        </Alert>
      ) : (
        <ul className="bo-dokumen" aria-label="Hasil pencarian perusahaan">
          {hasil.map((p) => (
            <li key={p.corporate_client_id}>
              <span>
                {p.legal_name} <Badge tone={p.status === "active" ? "success" : "neutral"}>{LABEL_STATUS_PERUSAHAAN[p.status]}</Badge>
              </span>{" "}
              <Button variant="secondary" disabled={sibuk} onClick={() => void pilihPerusahaan(p.corporate_client_id)}>
                Pilih
                <span className="bo-sr"> {p.legal_name}</span>
              </Button>
            </li>
          ))}
        </ul>
      )}
      {daftar === null ? null : (
        <form className="bo-form" aria-label="Tetapkan Super Admin HR" noValidate onSubmit={(e) => void tetapkan(e)}>
          <div className="bo-judul-baris">
            <h3>{daftar.company.legal_name}</h3>
            <Badge tone={daftar.company.status === "active" ? "success" : "neutral"}>{LABEL_STATUS_PERUSAHAAN[daftar.company.status]}</Badge>
          </div>
          {daftar.active_super_admins > 0 ? (
            <Alert variant="warning" title={`Perusahaan masih punya ${String(daftar.active_super_admins)} Super Admin HR aktif`}>
              Tetapkan hanya bila Super Admin tersebut benar tidak dapat dihubungi atau sudah tidak bekerja di perusahaan.
            </Alert>
          ) : null}
          <fieldset className="bo-fieldset bo-pilih-hr" aria-describedby={galatAnggota === undefined ? undefined : `${uid}-anggota-galat`}>
            <legend className="rs-field__label">HR yang ditetapkan</legend>
            <div className="bo-tabel-bungkus">
              <table className="bo-tabel rs-tabel-ringkas bo-tabel-isian-radio">
                <caption className="bo-sr">HR perusahaan</caption>
                <thead>
                  <tr>
                    <th scope="col">Pilih</th>
                    <th scope="col">Nama</th>
                    <th scope="col" className="rs-kol-lebar">
                      Email
                    </th>
                    <th scope="col" className="rs-kol-lebar">
                      Peran
                    </th>
                    <th scope="col" className="rs-kol-lebar">
                      Akun
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {daftar.members.map((m) => {
                    const boleh = bisaDitetapkan(m);
                    const id = `${uid}-hr-${m.corporate_member_id}`;
                    const peran = m.role === "super_admin" ? "Super Admin HR" : "HR";
                    const akun = m.account_active ? "Aktif" : "Belum aktif atau nonaktif";
                    return (
                      <tr key={m.corporate_member_id}>
                        <td className="rs-sel-pilih">
                          <input
                            id={id}
                            type="radio"
                            name={`${uid}-hr`}
                            value={m.corporate_member_id}
                            disabled={!boleh}
                            checked={anggota === m.corporate_member_id}
                            onChange={() => {
                              setAnggota(m.corporate_member_id);
                              setGalatIsian((x) => tanpa(x, "anggota"));
                            }}
                          />
                        </td>
                        <th scope="row" className="rs-sel-utama">
                          <label htmlFor={id}>{m.display_name}</label>
                          <RingkasPonsel
                            butir={[
                              { label: "Email", nilai: m.email_masked, penuh: true },
                              { label: "Peran", nilai: peran },
                              { label: "Akun", nilai: akun },
                            ]}
                          />
                        </th>
                        <td className="rs-kol-lebar">{m.email_masked}</td>
                        <td className="rs-kol-lebar">{peran}</td>
                        <td className="rs-kol-lebar">{akun}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            {galatAnggota === undefined ? null : (
              <p className="rs-field__error" id={`${uid}-anggota-galat`}>
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatAnggota}</span>
              </p>
            )}
          </fieldset>
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={`${uid}-alasan`}>
              Alasan penetapan
            </label>
            <select
              id={`${uid}-alasan`}
              className="rs-field__input"
              value={alasan}
              aria-invalid={galatAlasan === undefined ? undefined : true}
              aria-describedby={galatAlasan === undefined ? undefined : `${uid}-alasan-galat`}
              onChange={(e) => {
                setAlasan(e.target.value as AlasanPenetapan | "");
                setGalatIsian((x) => tanpa(x, "alasan"));
              }}
            >
              <option value="">Pilih alasan</option>
              {ALASAN_PENETAPAN.map((a) => (
                <option key={a} value={a}>
                  {LABEL_ALASAN_PENETAPAN[a]}
                </option>
              ))}
            </select>
            {galatAlasan === undefined ? null : (
              <p className="rs-field__error" id={`${uid}-alasan-galat`}>
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatAlasan}</span>
              </p>
            )}
          </div>
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={`${uid}-bukti`}>
              Bukti kewenangan
            </label>
            <FileInput
              id={`${uid}-bukti`}
              file={bukti}
              accept={JENIS_BUKTI}
              invalid={galatBukti !== undefined}
              aria-describedby={`${uid}-bukti-hint${galatBukti === undefined ? "" : ` ${uid}-bukti-galat`}`}
              onFileChange={(f) => {
                setBukti(f);
                setGalatIsian((x) => tanpa(x, "bukti"));
              }}
            />
            <p className="rs-field__hint" id={`${uid}-bukti-hint`}>
              JPG atau PNG paling besar 5 MiB, atau PDF paling besar 10 MiB. Isi berkas tidak pernah masuk log atau audit trail.
            </p>
            {galatBukti === undefined ? null : (
              <p className="rs-field__error" id={`${uid}-bukti-galat`}>
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatBukti}</span>
              </p>
            )}
          </div>
          <div className="bo-aksi">
            <Button type="submit" variant="primary" loading={sibuk} loadingLabel="Menetapkan...">
              Tetapkan sebagai Super Admin HR
            </Button>
            <Button type="button" variant="text" onClick={onBatal}>
              Batal
            </Button>
          </div>
        </form>
      )}
    </div>
  );
}
