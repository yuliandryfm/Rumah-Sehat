"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, TextField, RingkasPonsel } from "@rs/ui";
import { useMemo, useRef, useState } from "react";
import { buatKlienFaktur, POLA_NOMOR_FAKTUR, type FakturPajak, type GagalFaktur, type KlienFaktur } from "../../lib/invoice/faktur.ts";
import { hariIniWib } from "../../lib/mutasi/model.ts";
import { formatTanggal, formatWib } from "../../lib/verifikasi/model.ts";
import { KonfirmasiAksi } from "../pemulihan/KonfirmasiAksi.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface FakturPajakInvoiceProps {
  readonly csrfToken: string;
  readonly invoiceId: string;
  /** Status invoice yang dilihat Keuangan (UP-80). Nomor baru hanya untuk invoice Lunas (`paid`). */
  readonly statusInvoice: string;
  /** Nomor faktur yang tercatat, terbaru dulu; paling banyak satu `active`. */
  readonly faktur: readonly FakturPajak[];
  /** Dipanggil sesudah catat atau batalkan berhasil, untuk memuat ulang detail invoice. */
  readonly onBerubah: () => void;
  /** Hanya untuk test. */
  readonly klien?: KlienFaktur;
}

type Isian = "tax_invoice_number" | "tax_invoice_date";

const oleh = (saya: boolean | null | undefined): string => (saya === true ? "oleh Anda" : "oleh Keuangan lain");

/**
 * Nomor faktur pajak klinik pelaksana (US-1926 AC4-AC5, CR-057 Paket 4A; `[USER]` Q4 = A, KEPUTUSAN-1637). Klinik
 * menerbitkan faktur pajaknya di luar aplikasi; Keuangan mencatat nomornya di sini agar tampil di invoice HR dan
 * unduhannya. Satu nomor berlaku per invoice; nomor yang keliru dibatalkan lewat pembalik (catatan lama tetap tersimpan
 * sebagai riwayat), lalu nomor yang benar dicatat. Format nomor resmi menunggu konsultan pajak (PT-73): layar hanya
 * memeriksa panjang dan karakter. Status Lunas dan hak Keuangan tetap diputuskan API Rust.
 */
export function FakturPajakInvoice({ csrfToken, invoiceId, statusInvoice, faktur, onBerubah, klien }: FakturPajakInvoiceProps) {
  const api = useMemo(() => klien ?? buatKlienFaktur(csrfToken), [klien, csrfToken]);
  const [nomor, setNomor] = useState("");
  const [tanggal, setTanggal] = useState(hariIniWib());
  const [galatIsian, setGalatIsian] = useState<Partial<Record<Isian, string>>>({});
  const [galat, setGalat] = useState<GagalFaktur | null>(null);
  const [konfirmasi, setKonfirmasi] = useState(false);
  const [sibuk, setSibuk] = useState(false);
  const [info, setInfo] = useState<string | null>(null);
  const pemicu = useRef<HTMLButtonElement | null>(null);

  const berlaku = faktur.find((f) => f.status === "active") ?? null;
  const riwayat = faktur.filter((f) => f.status === "reversed");
  const lunas = statusInvoice === "paid";

  const periksa = (): Partial<Record<Isian, string>> => {
    const g: Partial<Record<Isian, string>> = {};
    const n = nomor.trim();
    if (n === "") g.tax_invoice_number = "Isi nomor faktur pajak dari klinik.";
    else if (!POLA_NOMOR_FAKTUR.test(n))
      g.tax_invoice_number = "Gunakan huruf, angka, titik, tanda hubung, atau garis miring saja, tanpa spasi (maksimal 64 karakter).";
    if (!/^\d{4}-\d{2}-\d{2}$/.test(tanggal)) g.tax_invoice_date = "Isi tanggal faktur pajak.";
    else if (tanggal > hariIniWib()) g.tax_invoice_date = "Tanggal faktur pajak tidak boleh setelah hari ini.";
    return g;
  };

  const catat = async (): Promise<void> => {
    if (sibuk) return;
    const g = periksa();
    setGalatIsian(g);
    setGalat(null);
    setInfo(null);
    if (Object.keys(g).length > 0) return;
    setSibuk(true);
    const h = await api.catat(invoiceId, nomor.trim(), tanggal);
    setSibuk(false);
    if (!h.ok) {
      const dariServer: Partial<Record<Isian, string>> = {};
      for (const e of h.isian) {
        if (e.field === "tax_invoice_number" || e.field === "tax_invoice_date") dariServer[e.field] ??= e.message;
      }
      setGalatIsian(dariServer);
      setGalat(h);
      return;
    }
    setNomor("");
    setInfo(`Nomor faktur pajak ${h.data.tax_invoice_number} tersimpan dan tampil di invoice HR.`);
    onBerubah();
  };

  const balik = async (): Promise<void> => {
    if (sibuk || berlaku === null) return;
    setSibuk(true);
    setGalat(null);
    setInfo(null);
    const h = await api.balik(invoiceId, berlaku.tax_invoice_ref_id);
    setSibuk(false);
    setKonfirmasi(false);
    if (!h.ok) {
      setGalat(h);
      pemicu.current?.focus();
      return;
    }
    setInfo(`Nomor ${h.data.tax_invoice_number} dibatalkan dan tidak lagi tampil di invoice HR. Catat nomor yang benar bila ada.`);
    onBerubah();
  };

  return (
    <section className="bo-panel" aria-labelledby="judul-faktur-pajak">
      <h2 id="judul-faktur-pajak">Faktur pajak klinik</h2>
      <p className="bo-sub">
        Faktur pajak diterbitkan klinik pelaksana di luar Ruang Sehat. Catat nomornya di sini agar tampil di invoice dan unduhan HR. Ruang Sehat tidak
        menerbitkan faktur pajak.
      </p>
      {info === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {info}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title={galat.kode === RC.fakturPajakMasihBerlaku ? "Masih ada nomor yang berlaku" : "Belum tersimpan"}>
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {berlaku === null ? null : (
        <>
          <dl className="bo-dl">
            <dt>Nomor faktur pajak</dt>
            <dd className="bo-angka">{berlaku.tax_invoice_number}</dd>
            <dt>Tanggal faktur</dt>
            <dd>{formatTanggal(berlaku.tax_invoice_date)}</dd>
            <dt>Dicatat</dt>
            <dd>
              {formatWib(berlaku.recorded_at)} {oleh(berlaku.recorded_by_me)}
            </dd>
          </dl>
          <div className="bo-aksi">
            <Button
              variant="secondary"
              aria-expanded={konfirmasi}
              onClick={(e) => {
                pemicu.current = e.currentTarget;
                setInfo(null);
                setKonfirmasi(true);
              }}
            >
              Batalkan nomor ini
            </Button>
          </div>
          {konfirmasi ? (
            <KonfirmasiAksi
              judul="Batalkan nomor faktur pajak ini?"
              labelAksi="Batalkan nomor"
              sibuk={sibuk}
              onBatal={() => {
                setKonfirmasi(false);
                pemicu.current?.focus();
              }}
              onKirim={() => void balik()}
            >
              <p>
                Nomor <strong>{berlaku.tax_invoice_number}</strong> tidak lagi tampil di invoice HR. Catatan lama tetap tersimpan sebagai riwayat, lalu Anda
                dapat mencatat nomor yang benar.
              </p>
            </KonfirmasiAksi>
          ) : null}
        </>
      )}
      {berlaku === null && !lunas ? <p className="rs-field__hint">Nomor faktur pajak dapat dicatat setelah invoice Lunas.</p> : null}
      {berlaku === null && lunas ? (
        <form
          className="bo-form"
          noValidate
          aria-label="Catat nomor faktur pajak"
          onSubmit={(e) => {
            e.preventDefault();
            void catat();
          }}
        >
          <TextField
            label="Nomor faktur pajak"
            value={nomor}
            maxLength={64}
            autoComplete="off"
            spellCheck={false}
            onChange={(e) => {
              setNomor(e.target.value);
            }}
            hint="Salin persis dari faktur pajak klinik."
            {...(galatIsian.tax_invoice_number === undefined ? {} : { error: galatIsian.tax_invoice_number })}
          />
          <TextField
            label="Tanggal faktur pajak"
            type="date"
            value={tanggal}
            max={hariIniWib()}
            onChange={(e) => {
              setTanggal(e.target.value);
            }}
            {...(galatIsian.tax_invoice_date === undefined ? {} : { error: galatIsian.tax_invoice_date })}
          />
          <div className="bo-aksi">
            <Button type="submit" loading={sibuk}>
              Simpan nomor faktur
            </Button>
          </div>
        </form>
      ) : null}
      {riwayat.length === 0 ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas">
            <caption className="bo-sr">Riwayat nomor faktur pajak yang dibatalkan</caption>
            <thead>
              <tr>
                <th scope="col">Nomor dibatalkan</th>
                <th scope="col" className="rs-kol-lebar">
                  Tanggal faktur
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Dibatalkan
                </th>
              </tr>
            </thead>
            <tbody>
              {riwayat.map((f) => (
                <tr key={f.tax_invoice_ref_id}>
                  <th scope="row" className="bo-angka rs-sel-utama">
                    {f.tax_invoice_number} <Badge tone="neutral">Dibatalkan</Badge>
                    <RingkasPonsel
                      butir={[
                        { label: "Tanggal faktur", nilai: formatTanggal(f.tax_invoice_date), penuh: true },
                        { label: "Dibatalkan", nilai: `${formatWib(f.reversed_at)} ${oleh(f.reversed_by_me)}`, penuh: true },
                      ]}
                    />
                  </th>
                  <td className="rs-kol-lebar">{formatTanggal(f.tax_invoice_date)}</td>
                  <td className="rs-kol-lebar">
                    {formatWib(f.reversed_at)} {oleh(f.reversed_by_me)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
