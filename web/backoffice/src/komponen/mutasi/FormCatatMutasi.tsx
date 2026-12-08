"use client";

import { RC } from "@rs/api-client";
import { Alert, Button, Icon, TextField } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useEffect, useId, useMemo, useState } from "react";
import { buatKlienMutasi, type Gagal, type KlienMutasi, type Pengaturan } from "../../lib/mutasi/klien.ts";
import { hariIniWib, uraiRupiah } from "../../lib/mutasi/model.ts";
import { Halaman } from "../Halaman.tsx";

export interface FormCatatMutasiProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienMutasi;
  /** Hanya untuk test: dipanggil dengan ID mutasi baru (bawaan: pindah ke detail). */
  readonly onTersimpan?: (id: string) => void;
}

const JENIS_BUKTI = "application/pdf,image/jpeg,image/png";

type Isian = "value_date" | "bank_reference" | "amount_idr" | "payer_name" | "payer_account_last4" | "transfer_note" | "bukti";

/**
 * Formulir catat mutasi (US-1910 AC1, AC8): data disalin dari rekening koran, bukti transfer diunggah lewat slot
 * bertanda tangan (ADR-018). Hanya 4 digit terakhir rekening pengirim yang diminta. Mutasi baru menunggu persetujuan
 * orang kedua (AC6). Validasi akhir di API Rust; galat per isian dari `errors[]`.
 */
export function FormCatatMutasi({ csrfToken, klien, onTersimpan }: FormCatatMutasiProps) {
  const api = useMemo(() => klien ?? buatKlienMutasi(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const idBukti = useId();
  const [pengaturan, setPengaturan] = useState<Pengaturan | null>(null);
  const [tanggal, setTanggal] = useState(hariIniWib());
  const [referensi, setReferensi] = useState("");
  const [nominal, setNominal] = useState("");
  const [pengirim, setPengirim] = useState("");
  const [empat, setEmpat] = useState("");
  const [berita, setBerita] = useState("");
  const [bukti, setBukti] = useState<File | null>(null);
  const [galatIsian, setGalatIsian] = useState<Partial<Record<Isian, string>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  useEffect(() => {
    void api.pengaturan().then((h) => { setPengaturan(h.ok ? h.data : { active: false }); });
  }, [api]);

  const periksa = (): Partial<Record<Isian, string>> => {
    const g: Partial<Record<Isian, string>> = {};
    if (!/^\d{4}-\d{2}-\d{2}$/.test(tanggal)) g.value_date = "Isi tanggal valuta dari rekening koran.";
    if (referensi.trim() === "") g.bank_reference = "Isi referensi bank persis seperti di rekening koran.";
    const n = uraiRupiah(nominal);
    if (n === null || n <= 0) g.amount_idr = "Isi nominal Rupiah bulat tanpa sen, misalnya 3.090.000.";
    if (pengirim.trim() === "") g.payer_name = "Isi nama pengirim seperti tertulis di rekening koran.";
    if (!/^\d{4}$/.test(empat)) g.payer_account_last4 = "Isi tepat 4 digit terakhir rekening pengirim.";
    if (bukti === null) g.bukti = "Pilih berkas bukti transfer (PDF, JPG, atau PNG).";
    return g;
  };

  const kirim = async (): Promise<void> => {
    if (sibuk) return;
    const g = periksa();
    setGalatIsian(g);
    setGalat(null);
    const n = uraiRupiah(nominal);
    if (Object.keys(g).length > 0 || bukti === null || n === null) return;
    setSibuk(true);
    const h = await api.catat(
      {
        value_date: tanggal,
        bank_reference: referensi.trim(),
        amount_idr: n,
        payer_name: pengirim.trim(),
        payer_account_last4: empat,
        transfer_note: berita.trim() === "" ? null : berita.trim(),
      },
      bukti,
    );
    setSibuk(false);
    if (!h.ok) {
      const dariServer: Partial<Record<Isian, string>> = {};
      for (const e of h.isian) {
        if (e.field in { value_date: 1, bank_reference: 1, amount_idr: 1, payer_name: 1, payer_account_last4: 1, transfer_note: 1 }) {
          dariServer[e.field as Isian] ??= e.message;
        } else if (e.field === "upload_slot_id" || e.field === "content_type" || e.field === "size_bytes") {
          dariServer.bukti ??= e.message;
        }
      }
      if (h.kode === RC.mutasiSudahTercatat) dariServer.bank_reference = "Referensi ini sudah tercatat untuk tanggal valuta dan rekening yang sama.";
      setGalatIsian(dariServer);
      setGalat(h);
      return;
    }
    if (onTersimpan !== undefined) onTersimpan(h.data.id);
    else router.push(`/mutasi-bank/${h.data.id}?baru=1`);
  };

  const nonaktif = pengaturan !== null && !pengaturan.active;
  return (
    <Halaman
      judul="Catat mutasi"
      remah={
        <>
          <Link href="/mutasi-bank" prefetch={false}>
            Mutasi bank
          </Link>
          <Icon name="chevron_right" size={16} />
          <span>Catat mutasi</span>
        </>
      }
    >
      <p className="bo-bantu">
        Salin data persis dari rekening koran, bukan dari bukti kiriman perusahaan. Status Lunas hanya lahir dari mutasi yang sudah dicocokkan orang kedua
        dengan rekening koran.
      </p>
      <form
        className="bo-form-sempit bo-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void kirim();
        }}
      >
        {galat === null ? null : (
          <Alert variant="danger" title={galat.kode === RC.mutasiSudahTercatat ? "Mutasi ini sudah tercatat" : "Mutasi belum tersimpan"}>
            {galat.pesan}
          </Alert>
        )}
        {nonaktif ? (
          <Alert variant="warning" title="Penagihan korporat belum aktif">
            Rekening penerimaan belum dikonfigurasi, sehingga mutasi belum dapat dicatat.
          </Alert>
        ) : (
          <Alert variant="info" title="Perlu persetujuan orang kedua">
            Setelah disimpan, mutasi menunggu Keuangan lain atau Super Admin. Anda tidak dapat menyetujui catatan Anda sendiri.
          </Alert>
        )}
        <fieldset className="bo-fieldset">
          <legend className="rs-field__label">Data dari rekening koran</legend>
          <TextField
            label="Rekening tujuan"
            value={pengaturan === null ? "Memuat..." : pengaturan.active ? `${pengaturan.bank_name ?? ""} •••• ${pengaturan.account_last4 ?? ""}` : "Belum dikonfigurasi"}
            readOnly
            hint="Rekening penerimaan Ruang Sehat yang tercetak di invoice."
          />
          <div className="bo-grid-2">
            <TextField
              label="Tanggal valuta"
              type="date"
              value={tanggal}
              max={hariIniWib()}
              onChange={(e) => { setTanggal(e.target.value); }}
              hint="Tanggal dana efektif, WIB."
              {...(galatIsian.value_date === undefined ? {} : { error: galatIsian.value_date })}
            />
            <TextField
              label="Nominal (Rp)"
              inputMode="numeric"
              value={nominal}
              onChange={(e) => { setNominal(e.target.value); }}
              hint="Bilangan bulat Rupiah, tanpa sen."
              {...(galatIsian.amount_idr === undefined ? {} : { error: galatIsian.amount_idr })}
            />
          </div>
          <TextField
            label="Referensi bank"
            value={referensi}
            maxLength={100}
            onChange={(e) => { setReferensi(e.target.value); }}
            hint="Persis seperti di rekening koran."
            {...(galatIsian.bank_reference === undefined ? {} : { error: galatIsian.bank_reference })}
          />
          <div className="bo-grid-2">
            <TextField
              label="Nama pengirim"
              value={pengirim}
              maxLength={200}
              onChange={(e) => { setPengirim(e.target.value); }}
              hint="Seperti tertulis di rekening koran."
              {...(galatIsian.payer_name === undefined ? {} : { error: galatIsian.payer_name })}
            />
            <TextField
              label="4 digit terakhir rekening pengirim"
              inputMode="numeric"
              maxLength={4}
              autoComplete="off"
              value={empat}
              onChange={(e) => { setEmpat(e.target.value.replace(/\D/g, "").slice(0, 4)); }}
              hint="Hanya 4 digit. Nomor lengkap tidak disimpan."
              {...(galatIsian.payer_account_last4 === undefined ? {} : { error: galatIsian.payer_account_last4 })}
            />
          </div>
          <TextField
            label="Berita transfer (opsional)"
            value={berita}
            maxLength={140}
            onChange={(e) => { setBerita(e.target.value); }}
            hint="Membantu mencari invoice. Tidak mengubah alokasi."
            {...(galatIsian.transfer_note === undefined ? {} : { error: galatIsian.transfer_note })}
          />
        </fieldset>
        <fieldset className="bo-fieldset">
          <legend className="rs-field__label">Bukti transfer</legend>
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={idBukti}>
              Berkas bukti transfer
            </label>
            <input
              id={idBukti}
              className="rs-field__input"
              type="file"
              accept={JENIS_BUKTI}
              aria-invalid={galatIsian.bukti === undefined ? undefined : true}
              aria-describedby={`${idBukti}-hint${galatIsian.bukti === undefined ? "" : ` ${idBukti}-galat`}`}
              onChange={(e) => { setBukti(e.target.files?.[0] ?? null); }}
            />
            <p className="rs-field__hint" id={`${idBukti}-hint`}>
              PDF, JPG, atau PNG. Hanya Keuangan yang dapat membuka. Isi berkas tidak pernah masuk log atau audit trail.
            </p>
            {galatIsian.bukti === undefined ? null : (
              <p className="rs-field__error" id={`${idBukti}-galat`}>
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatIsian.bukti}</span>
              </p>
            )}
          </div>
        </fieldset>
        <div className="bo-tombol-baris">
          <Link className="rs-btn rs-btn--secondary" href="/mutasi-bank" prefetch={false}>
            Batal
          </Link>
          <Button type="submit" loading={sibuk} loadingLabel="Menyimpan..." disabled={nonaktif}>
            Simpan dan kirim untuk persetujuan
          </Button>
        </div>
      </form>
    </Halaman>
  );
}
