"use client";

import { Alert, Badge, Button, Card, Icon, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { buatKlienKeluhan, type Gagal, type Hasil, type KlienKeluhan } from "../../lib/keluhan/klien.ts";
import {
  BATAS_TEKS,
  LABEL_KATEGORI,
  LABEL_PELAKU,
  LABEL_PENULIS,
  LABEL_STATUS,
  NADA_STATUS,
  formatWib,
  statusTujuan,
  uuidSah,
  type DetailKeluhan as Detail,
  type StatusTiket,
} from "../../lib/keluhan/model.ts";
import { LayarTanpaAksesKeluhan } from "./LayarTanpaAksesKeluhan.tsx";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DetailKeluhanProps {
  readonly csrfToken: string;
  readonly ticketId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienKeluhan;
}

function Teks({
  label,
  nilai,
  onUbah,
  galat,
  bantu,
}: {
  label: string;
  nilai: string;
  onUbah: (v: string) => void;
  galat?: string | null;
  bantu?: string;
}) {
  const id = useId();
  return (
    <div className="rs-field">
      <label className="rs-field__label" htmlFor={id}>
        {label}
      </label>
      <textarea
        id={id}
        className="rs-field__input bo-textarea"
        rows={3}
        maxLength={BATAS_TEKS}
        value={nilai}
        aria-describedby={bantu === undefined ? undefined : `${id}-bantu`}
        onChange={(e) => { onUbah(e.target.value); }}
      />
      {bantu === undefined ? null : (
        <p id={`${id}-bantu`} className="bo-bantu">
          {bantu}
        </p>
      )}
      {galat === null || galat === undefined ? null : (
        <p role="alert" className="rs-field__error">
          <span aria-hidden="true" className="rs-field__error-icon">!</span>
          <span>{galat}</span>
        </p>
      )}
    </div>
  );
}

/** Halaman tiket untuk Layanan Pelanggan (US-1104): percakapan, status, balasan, penerusan, dan tanggapan rekanan. */
export function DetailKeluhan({ csrfToken, ticketId, klien }: DetailKeluhanProps) {
  const api = useMemo(() => klien ?? buatKlienKeluhan(csrfToken), [klien, csrfToken]);
  const [detail, setDetail] = useState<Detail | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [balasan, setBalasan] = useState("");
  const [partnerId, setPartnerId] = useState("");
  const [catatan, setCatatan] = useState("");
  const [tanggapan, setTanggapan] = useState("");
  const [galatIsian, setGalatIsian] = useState<Record<string, string>>({});
  const idPartner = useId();

  const muat = useCallback(async () => {
    const h = await api.detail(ticketId);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setDetail(h.data);
  }, [api, ticketId]);

  useEffect(() => {
    void muat();
  }, [muat]);

  if (galat?.status === 403) return <LayarTanpaAksesKeluhan />;
  if (galat !== null) {
    return (
      <Halaman judul="Tiket keluhan">
        <Alert variant="danger" title="Tiket gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
        <Link href="/keluhan" className="rs-btn rs-btn--text">
          Kembali ke antrean
        </Link>
      </Halaman>
    );
  }
  if (detail === null) return <Card loading aria-label="Memuat tiket" />;

  const selesai = detail.status === "closed";
  const sudahDiteruskan = detail.forwards.length > 0;

  /** Menjalankan aksi tulis: sukses memuat ulang tiket, gagal menampilkan pesan dari kode. */
  const jalankan = async (aksi: () => Promise<Hasil<unknown>>, pesan: string, bersihkan: () => void) => {
    setSibuk(true);
    setInfo(null);
    const h = await aksi();
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      if (h.status === 409) await muat();
      return;
    }
    setGalatAksi(null);
    setGalatIsian({});
    bersihkan();
    setInfo(pesan);
    await muat();
  };

  const wajibTeks = (kunci: string, v: string): boolean => {
    if (v.trim() === "") {
      setGalatIsian({ [kunci]: "Teks wajib diisi." });
      return false;
    }
    return true;
  };

  const ubahStatus = (ke: StatusTiket) =>
    jalankan(() => api.ubahStatus(detail.ticket_id, ke), `Status diubah menjadi ${LABEL_STATUS[ke]}.`, () => undefined);

  const kirimBalasan = () => {
    if (!wajibTeks("balasan", balasan)) return;
    void jalankan(() => api.balas(detail.ticket_id, balasan), "Balasan terkirim ke pasien.", () => { setBalasan(""); });
  };

  const teruskan = () => {
    const g: Record<string, string> = {};
    if (!uuidSah(partnerId)) g["partner"] = "ID rekanan harus berupa UUID, misalnya 0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b.";
    if (catatan.trim() === "") g["catatan"] = "Catatan untuk rekanan wajib diisi.";
    setGalatIsian(g);
    if (Object.keys(g).length > 0) return;
    void jalankan(
      () => api.teruskan(detail.ticket_id, partnerId, catatan),
      "Tiket diteruskan ke rekanan.",
      () => { setPartnerId(""); setCatatan(""); },
    );
  };

  const catat = () => {
    if (!wajibTeks("tanggapan", tanggapan)) return;
    void jalankan(
      () => api.catatTanggapan(detail.ticket_id, tanggapan),
      "Tanggapan rekanan dicatat.",
      () => { setTanggapan(""); },
    );
  };

  return (
    <Halaman
      judul={<>Tiket {detail.ticket_number}</>}
      remah={
        <>
          <Link href="/keluhan" prefetch={false}>
            Keluhan
          </Link>
          <Icon name="chevron_right" size={16} />
          <span>Tiket</span>
        </>
      }
      sub={<Badge tone={NADA_STATUS[detail.status]}>{LABEL_STATUS[detail.status]}</Badge>}
    >
      <p>
        <Link href="/keluhan" className="rs-btn rs-btn--text">
          Kembali ke antrean
        </Link>
      </p>
      {info === null ? null : <Alert variant="success" title={info} />}
      {galatAksi === null ? null : (
        <Alert variant={galatAksi.status === 409 ? "warning" : "danger"} title="Tindakan gagal">
          <PesanGalat galat={galatAksi} />
        </Alert>
      )}
      <dl className="bo-dl">
        <dt>Kategori</dt>
        <dd>{LABEL_KATEGORI[detail.category] ?? detail.category}</dd>
        <dt>ID pasien</dt>
        <dd>{detail.patient_id}</dd>
        <dt>Dibuat</dt>
        <dd>{formatWib(detail.created_at)}</dd>
        <dt>Di status ini sejak</dt>
        <dd>{formatWib(detail.status_changed_at)}</dd>
      </dl>

      <section aria-label="Ubah status">
        <h2>Ubah status</h2>
        {selesai ? (
          <p className="bo-bantu">
            Tiket Selesai. Tiket dibuka kembali otomatis bila pasien membalas dalam 7 hari sejak ditutup.
          </p>
        ) : (
          <div className="bo-aksi">
            {statusTujuan(detail.status).map((s) => (
              <Button key={s} variant={s === "closed" ? "destructive" : "secondary"} disabled={sibuk} onClick={() => void ubahStatus(s)}>
                {LABEL_STATUS[s]}
              </Button>
            ))}
          </div>
        )}
      </section>

      <section aria-label="Percakapan">
        <h2>Percakapan</h2>
        <p className="bo-bantu">
          Pesan pasien dapat memuat data kesehatan dan tidak pernah terlihat rekanan. Hanya pesan bertanda &quot;Terlihat rekanan&quot;
          yang ditulis Layanan Pelanggan untuk rekanan.
        </p>
        <ol className="bo-galat-daftar">
          {detail.messages.map((m) => (
            <li key={m.message_id}>
              <Card>
                <div className="bo-judul-baris">
                  <strong>{LABEL_PENULIS[m.author_type] ?? m.author_type}</strong>
                  <span className="bo-kecil">{formatWib(m.created_at)}</span>
                  {m.visible_to_partner ? <Badge tone="info">Terlihat rekanan</Badge> : null}
                </div>
                <p>{m.body ?? "(isi sudah dimusnahkan sesuai retensi)"}</p>
              </Card>
            </li>
          ))}
        </ol>
        {selesai ? null : (
          <div className="bo-form">
            <Teks label="Balasan ke pasien" nilai={balasan} onUbah={setBalasan} galat={galatIsian["balasan"] ?? null} />
            <div className="bo-aksi">
              <Button variant="primary" loading={sibuk} onClick={kirimBalasan}>
                Kirim balasan
              </Button>
            </div>
          </div>
        )}
      </section>

      <section aria-label="Rekanan">
        <h2>Rekanan</h2>
        {sudahDiteruskan ? (
          <ul>
            {detail.forwards.map((f) => (
              <li key={f.partner_id}>
                Diteruskan ke rekanan {f.partner_id} pada {formatWib(f.forwarded_at)}
              </li>
            ))}
          </ul>
        ) : (
          <p className="bo-bantu">Tiket belum diteruskan ke rekanan.</p>
        )}
        <p className="bo-bantu">
          Halaman rekanan untuk melihat tiket belum tersedia di rilis ini. Penerusan menyimpan penandanya; tanggapan rekanan
          yang Anda terima di luar aplikasi dicatat di sini.
        </p>
        {selesai ? null : (
          <>
            <div className="bo-form">
              <h3>Teruskan ke rekanan</h3>
              <Alert variant="warning" title="Jangan menulis data klinis pasien">
                Catatan untuk rekanan tidak boleh memuat diagnosis, obat, hasil pemeriksaan, atau keluhan kesehatan pasien. Tulis
                hanya ringkasan masalah layanan atau transaksi. Penerusan tidak dapat ditarik kembali.
              </Alert>
              <div className="rs-field">
                <label className="rs-field__label" htmlFor={idPartner}>
                  ID rekanan
                </label>
                <input
                  id={idPartner}
                  className="rs-field__input"
                  value={partnerId}
                  autoComplete="off"
                  onChange={(e) => { setPartnerId(e.target.value); }}
                />
                {galatIsian["partner"] === undefined ? null : (
                  <p role="alert" className="rs-field__error">
                    <span aria-hidden="true" className="rs-field__error-icon">!</span>
                    <span>{galatIsian["partner"]}</span>
                  </p>
                )}
              </div>
              <Teks
                label="Catatan untuk rekanan"
                nilai={catatan}
                onUbah={setCatatan}
                galat={galatIsian["catatan"] ?? null}
                bantu="Tulis ringkasan masalah tanpa data kesehatan pasien. Pesan pasien tidak ikut diteruskan."
              />
              <div className="bo-aksi">
                <Button variant="secondary" loading={sibuk} onClick={teruskan}>
                  Teruskan
                </Button>
              </div>
            </div>
            {sudahDiteruskan ? (
              <div className="bo-form">
                <h3>Catat tanggapan rekanan</h3>
                <Teks
                  label="Tanggapan rekanan yang diterima di luar aplikasi"
                  nilai={tanggapan}
                  onUbah={setTanggapan}
                  galat={galatIsian["tanggapan"] ?? null}
                />
                <div className="bo-aksi">
                  <Button variant="secondary" loading={sibuk} onClick={catat}>
                    Catat tanggapan
                  </Button>
                </div>
              </div>
            ) : null}
          </>
        )}
      </section>

      <section aria-label="Riwayat status">
        <h2>Riwayat status</h2>
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas">
            <caption className="bo-sr">Riwayat status tiket</caption>
            <thead>
              <tr>
                <th scope="col">Waktu (WIB)</th>
                <th scope="col" className="rs-kol-lebar">
                  Dari
                </th>
                <th scope="col">Ke</th>
                <th scope="col" className="rs-kol-lebar">
                  Oleh
                </th>
              </tr>
            </thead>
            <tbody>
              {detail.status_history.map((h) => (
                <tr key={h.version}>
                  <td>{formatWib(h.created_at)}</td>
                  <td className="rs-kol-lebar">{h.from_status === null || h.from_status === undefined ? "-" : LABEL_STATUS[h.from_status]}</td>
                  <td className="rs-sel-utama">
                    {LABEL_STATUS[h.to_status]}
                    <RingkasPonsel
                      butir={[
                        { label: "Dari", nilai: h.from_status === null || h.from_status === undefined ? "-" : LABEL_STATUS[h.from_status] },
                        { label: "Oleh", nilai: LABEL_PELAKU[h.actor_type] ?? h.actor_type },
                      ]}
                    />
                  </td>
                  <td className="rs-kol-lebar">{LABEL_PELAKU[h.actor_type] ?? h.actor_type}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
    </Halaman>
  );
}
