"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { buatKlienPemulihan, type Gagal, type KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import {
  LABEL_STATUS,
  NADA_STATUS,
  TAB_ANTREAN,
  TEKS,
  TEKS_SELIDIKI,
  labelKanal,
  perluDiselidiki,
  tabBawaan,
  type DetailPemulihan as Detail,
  type ItemPemulihan,
  type KunciTab,
} from "../../lib/pemulihan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { AksiPemulihan } from "./AksiPemulihan.tsx";
import { DetailPemulihan } from "./DetailPemulihan.tsx";
import { FormCatatPermintaan } from "./FormCatatPermintaan.tsx";
import { PesanGalat } from "../PesanGalat.tsx";
import { Halaman } from "../Halaman.tsx";
import { useAntrean } from "../PenyediaAntrean.tsx";
import { useFokusPanelDetail } from "../useFokusPanelDetail.ts";

const JAM_SISTEM = (): number => Date.now();

export interface AntreanPemulihanProps {
  readonly csrfToken: string;
  /** Label sub-peran dari profil `GET /backoffice/v1/me` (K-14); kosong bila profil gagal dimuat. */
  readonly subPeran: readonly string[];
  /** Hanya untuk test. */
  readonly klien?: KlienPemulihan;
  /** Jam (ms epoch); hanya untuk test. */
  readonly jam?: () => number;
}

/**
 * Antrean pemulihan akses HR (rancangan §3.4, wireframe C15-1; ADR-032 7.3). Daftar tanpa isian pemohon; detail
 * diambil **hanya** saat staf menekan "Buka" pada baris (K-13, review keamanan S-03): tanpa tautan ke rute detail
 * (tidak ada prefetch), tanpa pemilihan baris otomatis saat halaman, tab, atau "Muat lebih banyak" dimuat, dan
 * tanpa polling. Setiap pembukaan detail tercatat E-05 di server.
 */
export function AntreanPemulihan({ csrfToken, subPeran, klien, jam }: AntreanPemulihanProps) {
  const api = useMemo(() => klien ?? buatKlienPemulihan(csrfToken), [klien, csrfToken]);
  const jamStabil = jam ?? JAM_SISTEM;
  const layananPelanggan = subPeran.includes("Layanan Pelanggan");
  /** Hitungan Beranda dan angka tab (TD-596): dimuat ulang setelah permintaan dicatat atau status permintaan berubah. */
  const { muatUlang: muatUlangHitungan } = useAntrean();
  const [tab, setTab] = useState<KunciTab>(() => tabBawaan(subPeran));
  const [item, setItem] = useState<readonly ItemPemulihan[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [formCatat, setFormCatat] = useState(false);
  const [bukaId, setBukaId] = useState<string | null>(null);
  const [detail, setDetail] = useState<Detail | null>(null);
  const [galatDetail, setGalatDetail] = useState<Gagal | null>(null);
  const [sibukDetail, setSibukDetail] = useState(false);
  // Panel detail di bawah tabel (ponsel): digulir ke awal dan fokus ke judulnya setelah isi tiba (TD-2501).
  const panelRef = useFokusPanelDetail(detail !== null || galatDetail !== null ? bukaId : null);
  /** Nomor permintaan antrean terakhir: jawaban terlambat (tab sudah berganti) dibuang. */
  const urutan = useRef(0);
  /** Nomor permintaan detail terakhir: detail baris lama yang datang terlambat dibuang. */
  const urutanDetail = useRef(0);

  const muat = useCallback(
    async (kunci: KunciTab, cursor?: string) => {
      const nomor = cursor === undefined ? ++urutan.current : urutan.current;
      const s = TAB_ANTREAN.find((t) => t.kunci === kunci)?.saringan ?? {};
      const h = await api.antrean(s, cursor);
      if (nomor !== urutan.current) return;
      if (!h.ok) {
        setGalat(h);
        if (cursor === undefined) setItem(null);
        return;
      }
      setGalat(null);
      setItem((lama) => (cursor === undefined || lama === null ? h.data.items : [...lama, ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api],
  );

  useEffect(() => {
    setItem(null);
    void muat(tab);
  }, [muat, tab]);

  const tutupDetail = useCallback(() => {
    // Data pribadi detail (isian pemohon, nomor kantor) dibuang dari memori saat panel ditutup.
    urutanDetail.current += 1;
    setBukaId(null);
    setDetail(null);
    setGalatDetail(null);
    setSibukDetail(false);
  }, []);

  /** Satu-satunya jalan mengambil detail: tindakan staf (klik "Buka" atau "Muat ulang detail"). */
  const buka = async (id: string) => {
    const nomor = ++urutanDetail.current;
    setInfo(null);
    setBukaId(id);
    setDetail(null);
    setGalatDetail(null);
    setSibukDetail(true);
    const h = await api.detail(id);
    if (nomor !== urutanDetail.current) return;
    setSibukDetail(false);
    if (!h.ok) {
      setGalatDetail(h);
      return;
    }
    setDetail(h.data);
  };

  const gantiTab = (k: KunciTab) => {
    if (k === tab) return;
    tutupDetail();
    setTab(k);
  };

  if (galat?.status === 403 && galat.kode !== RC.csrfDitolak) {
    return (
      <Halaman judul="Pemulihan akses HR">
        <Alert variant="warning" title="Tidak ada akses">
          {TEKS.tanpaAkses}
        </Alert>
      </Halaman>
    );
  }

  return (
    <Halaman
      judul="Pemulihan akses HR"
      {...(layananPelanggan && !formCatat
        ? {
            samping: (
              <Button
                variant="secondary"
                onClick={() => {
                  setInfo(null);
                  setFormCatat(true);
                }}
              >
                Catat permintaan dari telepon/email
              </Button>
            ),
          }
        : {})}
    >
      {formCatat ? (
        <Card>
          <FormCatatPermintaan
            api={api}
            onBatal={() => { setFormCatat(false); }}
            onDiterima={() => {
              setFormCatat(false);
              setInfo(TEKS.diterima);
              muatUlangHitungan();
              void muat(tab);
            }}
          />
        </Card>
      ) : null}
      {info === null ? null : <Alert variant="success" title={info} />}
      <div role="group" aria-label="Saringan antrean" className="bo-aksi bo-tab">
        {TAB_ANTREAN.map((t) => (
          <Button key={t.kunci} variant={t.kunci === tab ? "primary" : "secondary"} aria-pressed={t.kunci === tab} onClick={() => { gantiTab(t.kunci); }}>
            {t.label}
          </Button>
        ))}
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Antrean gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      <div className="bo-verif">
        <section aria-label="Antrean">
          {item === null && galat === null ? (
            <Card loading aria-label="Memuat antrean" />
          ) : item !== null && item.length === 0 ? (
            <Card>
              <h2>Antrean kosong</h2>
              <p>Tidak ada permintaan pada saringan ini.</p>
            </Card>
          ) : item === null ? null : (
            <div className="bo-tabel-bungkus">
              <table className="bo-tabel rs-tabel-ringkas">
                <caption className="bo-sr">Permintaan pemulihan akses HR</caption>
                <thead>
                  <tr>
                    <th scope="col" className="rs-kol-lebar">
                      Diperbarui (WIB)
                    </th>
                    <th scope="col">Perusahaan</th>
                    <th scope="col" className="rs-kol-lebar">
                      Akun
                    </th>
                    <th scope="col" className="rs-kol-lebar">
                      Kanal
                    </th>
                    <th scope="col">Status</th>
                    <th scope="col">Aksi</th>
                  </tr>
                </thead>
                <tbody>
                  {item.map((r) => (
                    <tr key={r.request_id} aria-selected={r.request_id === bukaId}>
                      <td className="rs-kol-lebar">{formatWib(r.updated_at)}</td>
                      <th scope="row" className="rs-sel-utama">
                        <span>{r.corporate_legal_name}</span>
                        <RingkasPonsel
                          butir={[
                            { label: "Akun", nilai: r.requester_email_masked, penuh: true },
                            { label: "Kanal", nilai: labelKanal(r.channel) },
                            { label: "Diperbarui", nilai: formatWib(r.updated_at), penuh: true },
                          ]}
                        />
                      </th>
                      <td className="rs-kol-lebar">{r.requester_email_masked}</td>
                      <td className="rs-kol-lebar">{labelKanal(r.channel)}</td>
                      <td>
                        <span className="bo-aksi">
                          <Badge tone={NADA_STATUS[r.status]}>{LABEL_STATUS[r.status]}</Badge>
                          {perluDiselidiki(r) ? <Badge tone="warning">{TEKS_SELIDIKI}</Badge> : null}
                        </span>
                      </td>
                      <td>
                        <Button
                          variant="secondary"
                          disabled={sibukDetail}
                          aria-label={`Buka permintaan ${r.corporate_legal_name} ${r.requester_email_masked}`}
                          onClick={() => void buka(r.request_id)}
                        >
                          Buka
                        </Button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {berikut === null ? null : (
                <Button variant="secondary" onClick={() => void muat(tab, berikut)}>
                  Muat lebih banyak
                </Button>
              )}
            </div>
          )}
        </section>

        {bukaId === null ? null : (
          <section ref={panelRef} aria-label="Detail permintaan" className="bo-verif-detail">
            {detail === null && galatDetail === null ? <Card loading aria-label="Memuat detail" /> : null}
            {detail === null ? null : (
              <DetailPemulihan detail={detail}>
                <AksiPemulihan
                  key={`${detail.request_id}-${detail.status}`}
                  detail={detail}
                  subPeran={subPeran}
                  api={api}
                  jam={jamStabil}
                  onSelesai={(pesan) => {
                    tutupDetail();
                    setInfo(pesan);
                    muatUlangHitungan();
                    void muat(tab);
                  }}
                  onMuatUlang={() => void buka(detail.request_id)}
                />
              </DetailPemulihan>
            )}
            {galatDetail === null ? null : (
              <Alert variant="danger" title="Detail gagal dimuat">
                <PesanGalat galat={galatDetail} />
              </Alert>
            )}
            <div className="bo-aksi">
              <Button variant="text" onClick={tutupDetail}>
                Tutup
              </Button>
            </div>
          </section>
        )}
      </div>
    </Halaman>
  );
}
