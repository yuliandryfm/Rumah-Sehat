"use client";

import { Alert, Badge, Button, Dialog, RadioCard, RadioCardGroup, TextField } from "@rs/ui";
import { useMemo, useState } from "react";
import type { Gagal } from "../../lib/hak-subjek/klien.ts";
import {
  LABEL_IDENTITAS,
  LABEL_KELAMIN,
  NADA_IDENTITAS,
  buatKlienPerbaikan,
  daftarField,
  fieldBerubah,
  memicuVerifikasiUlang,
  type DataSubjek,
  type IsianPerbaikan,
  type JenisKelamin,
  type KlienPerbaikan,
} from "../../lib/hak-subjek/perbaikan.ts";
import { PesanGalat } from "../PesanGalat.tsx";

export interface PerbaikanDataSubjekProps {
  readonly csrfToken: string;
  readonly requestId: string;
  /** Subjek pemilik akun (`true`), anggota keluarga (`false`), atau tidak diketahui (`null`). */
  readonly subjekPemilik: boolean | null;
  /** Dipanggil bila server menjawab 409 (status permintaan berubah): halaman memuat ulang detail. */
  readonly onKonflik: () => void;
  /** Hanya untuk test. */
  readonly klien?: KlienPerbaikan;
}

const KELAMIN: readonly JenisKelamin[] = ["female", "male"];

function formatTanggal(iso: string): string {
  const d = new Date(`${iso}T00:00:00Z`);
  if (Number.isNaN(d.getTime())) return iso;
  return new Intl.DateTimeFormat("id-ID", { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" }).format(d);
}

function isianDari(d: DataSubjek): IsianPerbaikan {
  return { namaLengkap: d.full_name, tanggalLahir: d.birth_date, jenisKelamin: d.sex };
}

/**
 * Panel perbaikan data diri subjek permintaan perbaikan yang sedang Diproses (US-1603 AC5). Data diri baru dibuka atas
 * tindakan Petugas PDP (pembukaan tercatat E-05 di server), lalu nama, tanggal lahir, dan jenis kelamin dapat diperbaiki.
 * Perbaikan nama atau tanggal lahir saat identitas Disetujui mengembalikan status identitas ke "Menunggu verifikasi".
 */
export function PerbaikanDataSubjek({ csrfToken, requestId, subjekPemilik, onKonflik, klien }: PerbaikanDataSubjekProps) {
  const api = useMemo(() => klien ?? buatKlienPerbaikan(csrfToken), [klien, csrfToken]);
  const [awal, setAwal] = useState<DataSubjek | null>(null);
  const [isian, setIsian] = useState<IsianPerbaikan | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatIsian, setGalatIsian] = useState<Record<string, string>>({});
  const [info, setInfo] = useState<string | null>(null);
  const [konfirmasi, setKonfirmasi] = useState(false);

  const gagal = (h: Gagal) => {
    setGalat(h);
    setGalatIsian({ ...h.isian });
    if (h.status === 409) onKonflik();
  };

  const buka = async () => {
    setSibuk(true);
    const h = await api.dataSubjek(requestId);
    setSibuk(false);
    if (!h.ok) {
      gagal(h);
      return;
    }
    setGalat(null);
    setAwal(h.data);
    setIsian(isianDari(h.data));
  };

  const ubah = (kunci: keyof IsianPerbaikan, field: string, nilai: string) => {
    setIsian((i) => (i === null ? i : { ...i, [kunci]: nilai }));
    setInfo(null);
    setGalatIsian((g) => (g[field] === undefined ? g : Object.fromEntries(Object.entries(g).filter(([k]) => k !== field))));
  };

  const subjek = subjekPemilik === true ? "pemilik akun" : subjekPemilik === false ? "anggota keluarga pemilik akun" : "subjek data";

  if (awal === null || isian === null) {
    return (
      <section className="bo-panel" aria-labelledby="judul-perbaikan">
        <h2 id="judul-perbaikan">Perbaikan data diri subjek</h2>
        <p>
          Buka data diri {subjek} untuk dicocokkan dengan keterangan pemohon, lalu perbaiki nama lengkap, tanggal lahir, atau jenis kelamin bila permintaan
          disetujui. Pembukaan data diri tercatat di audit trail.
        </p>
        {galat === null ? null : (
          <Alert variant={galat.status === 409 ? "warning" : "danger"} title="Data diri gagal dibuka">
            <PesanGalat galat={galat} />
          </Alert>
        )}
        <div className="bo-aksi">
          <Button variant="secondary" loading={sibuk} onClick={() => void buka()}>
            Buka data diri subjek
          </Button>
        </div>
      </section>
    );
  }

  const berubah = fieldBerubah(awal, isian);
  const verifikasiUlang = memicuVerifikasiUlang(awal, berubah);

  const periksa = (): boolean => {
    const g: Record<string, string> = {};
    if (isian.namaLengkap.trim() === "") g["full_name"] = "Nama lengkap wajib diisi.";
    if (isian.tanggalLahir === "") g["birth_date"] = "Tanggal lahir wajib diisi.";
    setGalatIsian(g);
    return Object.keys(g).length === 0;
  };

  const simpan = async () => {
    setSibuk(true);
    const h = await api.perbaiki(requestId, isian);
    setSibuk(false);
    setKonfirmasi(false);
    if (!h.ok) {
      gagal(h);
      return;
    }
    setGalat(null);
    setGalatIsian({});
    setAwal(h.data.subject);
    setIsian(isianDari(h.data.subject));
    setInfo(
      h.data.changed_fields.length === 0
        ? "Tidak ada perubahan: isian sama dengan data tersimpan."
        : `Perbaikan tersimpan: ${daftarField(h.data.changed_fields)}.${
            h.data.reverification_requested ? " Status identitas kini Menunggu verifikasi; Verifikator memeriksanya ulang." : ""
          } Sebutkan data yang diperbaiki di tanggapan kepada pasien.`,
    );
  };

  const hint = (field: "full_name" | "birth_date", tersimpan: string): string | undefined => (berubah.includes(field) ? `Tersimpan: ${tersimpan}` : undefined);
  const hintNama = hint("full_name", awal.full_name);
  const hintLahir = hint("birth_date", formatTanggal(awal.birth_date));

  return (
    <section className="bo-panel" aria-labelledby="judul-perbaikan">
      <h2 id="judul-perbaikan">Perbaikan data diri subjek</h2>
      <dl className="bo-dl">
        <dt>Subjek data</dt>
        <dd>{awal.is_account_owner ? "Pemilik akun" : "Anggota keluarga pemilik akun"}</dd>
        <dt>Status identitas</dt>
        <dd>
          <Badge tone={NADA_IDENTITAS[awal.identity_status]}>{LABEL_IDENTITAS[awal.identity_status]}</Badge>
        </dd>
      </dl>
      {info === null ? null : <Alert variant="success" title={info} />}
      {galat === null ? null : (
        <Alert variant={galat.status === 409 ? "warning" : "danger"} title="Perbaikan gagal disimpan">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {awal.identity_status === "approved" ? (
        <Alert variant="info" title="Identitas subjek sudah Disetujui">
          Memperbaiki nama lengkap atau tanggal lahir mengembalikan status identitas ke Menunggu verifikasi. Verifikator memeriksanya ulang dengan dokumen
          identitas yang sama; selama itu layanan yang mensyaratkan identitas terverifikasi belum dapat dipesan untuk subjek ini.
        </Alert>
      ) : null}
      <div className="bo-form">
        <TextField
          label="Nama lengkap"
          autoComplete="off"
          maxLength={100}
          value={isian.namaLengkap}
          {...(hintNama === undefined ? {} : { hint: hintNama })}
          {...(galatIsian["full_name"] === undefined ? {} : { error: galatIsian["full_name"] })}
          onChange={(e) => {
            ubah("namaLengkap", "full_name", e.target.value);
          }}
        />
        <TextField
          label="Tanggal lahir"
          type="date"
          autoComplete="off"
          value={isian.tanggalLahir}
          {...(hintLahir === undefined ? {} : { hint: hintLahir })}
          {...(galatIsian["birth_date"] === undefined ? {} : { error: galatIsian["birth_date"] })}
          onChange={(e) => {
            ubah("tanggalLahir", "birth_date", e.target.value);
          }}
        />
        <RadioCardGroup legend="Jenis kelamin" {...(galatIsian["sex"] === undefined ? {} : { error: galatIsian["sex"] })}>
          {KELAMIN.map((k) => (
            <RadioCard
              key={k}
              name={`kelamin-${requestId}`}
              title={LABEL_KELAMIN[k]}
              {...(berubah.includes("sex") && awal.sex === k ? { description: "Tersimpan" } : {})}
              checked={isian.jenisKelamin === k}
              onChange={() => {
                ubah("jenisKelamin", "sex", k);
              }}
            />
          ))}
        </RadioCardGroup>
        <p className="bo-bantu">
          NIK tidak diubah di sini: bila NIK keliru, minta pasien mengunggah ulang dokumen identitas dari aplikasi, dan status identitas otomatis kembali
          Menunggu verifikasi. Nomor HP dan alamat diubah pasien sendiri di aplikasi.
        </p>
        <div className="bo-aksi">
          <Button
            variant="primary"
            disabled={sibuk || berubah.length === 0}
            onClick={() => {
              if (periksa()) setKonfirmasi(true);
            }}
          >
            Simpan perbaikan
          </Button>
          {berubah.length === 0 ? null : (
            <Button
              variant="text"
              disabled={sibuk}
              onClick={() => {
                setIsian(isianDari(awal));
                setGalatIsian({});
              }}
            >
              Kembalikan isian
            </Button>
          )}
        </div>
      </div>

      <Dialog
        open={konfirmasi}
        role="alertdialog"
        title="Simpan perbaikan data diri?"
        description={
          <>
            Yang berubah: {daftarField(berubah)}.
            {verifikasiUlang ? " Status identitas subjek kembali ke Menunggu verifikasi sampai Verifikator memeriksanya ulang." : null} Perubahan tercatat di
            audit trail.
          </>
        }
        dismissible={!sibuk}
        onClose={() => {
          setKonfirmasi(false);
        }}
        actions={
          <>
            <Button
              variant="text"
              disabled={sibuk}
              onClick={() => {
                setKonfirmasi(false);
              }}
            >
              Periksa lagi
            </Button>
            <Button variant="primary" loading={sibuk} onClick={() => void simpan()}>
              Simpan perbaikan
            </Button>
          </>
        }
      />
    </section>
  );
}
