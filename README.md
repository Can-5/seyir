# Seyir

Claude'un video izlemesini ve oyun oynamasını sağlayan araç. Claude Code'a MCP sunucusu olarak bağlanır.

**Video.** Bir dosyayı ya da web adresini açar, sahne değişimlerine göre seçilmiş kareleri zamanlarıyla tek bir sayfada gösterir, söylenenleri yazıya döker. Altyazı varsa onu kullanır, yoksa konuşmayı bu bilgisayarda tanır.

**Oyun.** Oyunu görünmez bir ekranda açar; senin ekranına, farene ve klavyene dokunmaz. Claude düşünürken oyun donar ve oyunun saati de durur, bu yüzden hızlı oyunlar da oynanabilir. Web oyunları, Godot oyunları ve X11 ile çalışan pencereli programlar açılır.

## Kurulum

Gerekenler: Linux (AVX2 destekli x86-64), systemd, `gamescope`, `bubblewrap`, `ffmpeg`. Web videoları için `yt-dlp` ve Node, web oyunları için Chromium (Playwright'ınki de olur).

```sh
tar xf seyir-0.1.0-linux-x86_64.tar.gz && seyir-0.1.0-linux-x86_64/install.sh
claude plugin marketplace add Can-5/seyir
claude plugin install seyir@seyir
```

Kaynaktan: `tools/package.sh --install` (Rust ve CMake ister).

## Araçlar

| Araç | İşi |
| --- | --- |
| `video_watch` | Videonun tamamını ya da bir bölümünü izler: kareler ve konuşma |
| `video_look` | Tek bir ana, istenirse karenin bir parçasına büyüterek bakar |
| `game_start` | Oyunu görünmez ekranda başlatır |
| `game_play` | Tuş, fare ve bakış adımlarını uygular, yoldan kareler getirir |
| `game_look` | Donmuş oyuna ve oyunun günlüğüne bakar |
| `game_stop` | Oyunu bitirir |

## Güvenlik

Oyun bubblewrap ile kapatılır: ev klasörünü, ortam değişkenlerini, diğer programları ve (istenmedikçe) ağı görmez. Kendi klasörüne yazdıkları oyun bitince silinir. Adresle açılan web sayfaları ağa çıkar.

## Sınırlar

- Claude videoyu kare kare görür; iki kare arasında olanı kaçırabilir. Müziği ve ses tonunu duymaz.
- Oyunların sesi yoktur.
- Yalnızca Wayland ile çalışan programlar, Steam'in kendisi ve hile koruması olan oyunlar açılmaz.
- Statik derlenmiş ve 32 bit programlarda oyun donar ama saati durmaz.
- İnternetten alınan videolar `~/.cache/seyir` içinde kalır; istediğin zaman silebilirsin.

MIT lisansı.
