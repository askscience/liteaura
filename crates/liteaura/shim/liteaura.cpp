// Qt 6 + QtWebEngine **Quick** shim for the LiteAura kiosk shell. See liteaura.h.
//
// Everything Qt lives here: the window, the app view, the Browser plugin's page
// views, the QWebChannel IPC bridge, permissions, signals -> Rust callbacks.
// All policy (config, command protocol, queues, scale, gestures, benchmark) is
// Rust.
//
// The app view and every page view are **items in one QQuickWidget scene**, not
// separate native windows. That is the point: the page is composited by the
// same renderer as the app's own DOM, so it moves in the same frame as its
// window, never blanks, and needs no X Shape masking.
//
//   geometry   -- item x/y/w/h (there is no separate window to move)
//   holes      -- where an HTML popup or a higher window overlaps the page, the
//                 page item is cut: a MultiEffect alpha mask for the visuals,
//                 `enabled` for input (a disabled item passes the press to the
//                 app view below, like an X Shape input region)
//   visibility -- item visible (hidden tile, overview, launcher); hiding is
//                 the shell's decision, freezing is the engine's (see the
//                 lifecycleState binding in kPageQml: a hidden page playing
//                 audio keeps running, an idle one is suspended)
//
// Scene: root -> [ appView (WebEngineView), pagesLayer -> page items, maskImage ]

#include "liteaura.h"

#include "ipc_bridge.h"

#include <QApplication>
#include <QBuffer>
#include <QClipboard>
#include <QCoreApplication>
#include <QDir>
#include <QElapsedTimer>
#include <QFile>
#include <QFileDialog>
#include <QFileInfo>
#include <QGuiApplication>
#include <QHash>
#include <cmath>
#include <QCursor>
#include <QImage>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QKeyEvent>
#include <QKeySequence>
#include <QLocale>
#include <QSet>
#include <QMainWindow>
#include <QMoveEvent>
#include <QPainter>
#include <QPalette>
#include <QPointer>
#include <QQmlComponent>
#include <QQmlContext>
#include <QQmlEngine>
#include <QQuickImageProvider>
#include <QQuickItem>
#include <QQuickItemGrabResult>
#include <QQuickWidget>
#include <QRegularExpression>
#include <QScreen>
#include <QStandardPaths>
#include <QStyle>
#include <QThreadPool>
#include <QTimer>
#include <QUrl>
#include <QVariant>
#include <QtWebChannelQuick/qqmlwebchannel.h>
#include <QPageLayout>
#include <QPageSize>
#include <QTemporaryDir>
#include <QWebEngineDownloadRequest>
#include <QWebEngineGlobalSettings>
#include <QWebEnginePage>
#include <QWebEnginePermission>
#include <QWebEngineProfile>
#include <QWebEngineSettings>
#include <QWebEngineUrlRequestInfo>
#include <QWebEngineUrlRequestInterceptor>
#include <QtQml/qqml.h>
#include <QtWebEngineQuick/qquickwebenginedownloadrequest.h>
#include <QtWebEngineQuick/qquickwebengineprofile.h>
#include <QtWebEngineQuick/qtwebenginequickglobal.h>

#include <atomic>
#include <memory>
#include <cstdio>
#include <cstdlib>

/// Origin of the kiosk app view, captured from `liteaura_qt_run`'s start URL.
/// Main-frame navigation and the privileged IPC bridge only trust this origin;
/// every other page is a browsing child view.
static QUrl g_app_origin;

static QString origin_of(const QUrl &url) {
    QString origin = url.scheme() + QStringLiteral("://") + url.host();
    if (url.port() != -1) {
        origin += QStringLiteral(":") + QString::number(url.port());
    }
    return origin;
}

static bool is_app_origin(const QUrl &url) {
    return g_app_origin.isValid() && url.isValid() &&
           origin_of(url).compare(origin_of(g_app_origin), Qt::CaseInsensitive) == 0;
}

namespace {

/// Scripts injected into every page (bootstrap + `liteaura_qt_inject_script`).
struct InjectedScript {
    QString name;
    QString source;
};

struct Context {
    QQuickWidget *scene = nullptr;
    QQuickItem *scene_root = nullptr;
    QObject *app_view = nullptr;
    QObject *mask_image = nullptr;
    QQuickWebEngineProfile *profile = nullptr;
    QQuickWebEngineProfile *otr_profile = nullptr;
    liteaura_ipc_cb ipc_cb = nullptr;
    liteaura_view_cb view_cb = nullptr;
    liteaura_pump_cb pump_cb = nullptr;
    liteaura_js_cb js_cb = nullptr;
    void *userdata = nullptr;
    QHash<QString, QObject *> children;
    QString bootstrap;
};

// One shell per process (the kiosk); free functions reach it through this.
Context *g_ctx = nullptr;

// The pump timer, published for `liteaura_qt_pump_rate`, which the gesture reader
// calls from its own thread. Null outside `liteaura_qt_run`'s event loop.
static std::atomic<QTimer *> g_pump_timer{nullptr};

// Scripts injected into every page, registered before the shell starts.
QList<InjectedScript> g_pending_scripts;

/// The one injected script the shield toggle owns: the YouTube ad scriptlet,
/// registered by Rust under exactly this name. Everything else in
/// `g_pending_scripts` is load-bearing and always runs.
const char *kFilterScriptName = "liteaura:youtube";

/// Whether the ad-filter scriptlets belong in a view's collection. Set by Rust
/// (the shield state), and read every time a collection is built or rebuilt.
bool g_filter_scripts = false;

// Ad filtering + the Google sign-in User-Agent override (Rust owns the engine).
liteaura_filter_cb g_filter_cb = nullptr;
liteaura_ua_cb g_ua_cb = nullptr;
liteaura_family_cb g_family_cb = nullptr;
bool g_family_youtube = false;
QString g_family_doh;

// The download manager's Rust side.
liteaura_download_cb g_download_cb = nullptr;
void *g_cb_userdata = nullptr;
QString g_downloads_dir;
int g_download_seq = 0;
QHash<QString, QPointer<QQuickWebEngineDownloadRequest>> g_downloads;

// Copy events from Browser-plugin child views (the app's DOM cannot see them).
liteaura_clipboard_cb g_clipboard_cb = nullptr;

/// One accelerator of the page-view key filter (`liteaura_qt_set_shortcuts`).
struct ShortcutBinding {
    QString action;
    bool finding_only = false;
};

/// Canonical keys (`ctrl+alt+shift+meta+key`) -> what they are reported as.
QHash<QString, ShortcutBinding> g_shortcuts;

/// Page views with a find in progress (a non-empty find op, not yet ended):
/// the `finding` bindings (Escape) apply only there.
QSet<QString> g_finding;

/// Page views holding their own fullscreen (a video player's button). The
/// engine leaves it only when told: Chrome's Escape handling is not part of
/// QtWebEngine, so the key filter turns Escape into `ExitFullScreen`.
QSet<QString> g_page_fullscreen;

/// Page views printing to PDF right now, so a second request is answered
/// instead of silently dropped by the engine.
QSet<QString> g_printing;

// Debug hooks (probe / LITEAURA_QT_EVAL) and their result routing.
bool g_probe = false;
/// The shell's data dir, where the last app colour scheme is kept for the next
/// start (`apply_page_color_scheme`).
QString g_data_dir;
bool g_eval_exit = false;

/// Intercepts every request in a profile: asks the Rust engine whether to
/// block, and applies the per-host User-Agent override. Runs on QtWebEngine's
/// IO thread, so it only touches thread-safe globals and the Rust engine.
class ShinyRequestInterceptor : public QWebEngineUrlRequestInterceptor {
public:
    void interceptRequest(QWebEngineUrlRequestInfo &info) override {
        const QUrl url = info.requestUrl();
        if (g_family_cb) {
            const QByteArray fu = url.toString(QUrl::FullyEncoded).toUtf8();
            if (const char *r = g_family_cb(g_cb_userdata, fu.constData(), static_cast<int>(info.resourceType()))) {
                if (r[0] == '!' && r[1] == '\0') {
                    info.block(true);
                } else {
                    info.redirect(QUrl(QString::fromUtf8(r)));
                }
                return;
            }
            if (g_family_youtube) {
                const QString h = url.host().toLower();
                if (h == QLatin1String("youtube.com") || h.endsWith(QLatin1String(".youtube.com"))
                    || h == QLatin1String("youtube-nocookie.com") || h.endsWith(QLatin1String(".youtube-nocookie.com"))
                    || h == QLatin1String("youtubei.googleapis.com") || h == QLatin1String("youtube.googleapis.com")) {
                    info.setHttpHeader(QByteArrayLiteral("YouTube-Restrict"), QByteArrayLiteral("Strict"));
                }
            }
        }
        if (g_ua_cb) {
            const QByteArray host = url.host().toUtf8();
            if (const char *ua = g_ua_cb(g_cb_userdata, host.constData())) {
                info.setHttpHeader(QByteArrayLiteral("User-Agent"), QByteArray(ua));
            }
        }
        if (!g_filter_cb) return;
        const QByteArray u = url.toString(QUrl::FullyEncoded).toUtf8();
        const QByteArray fp = info.firstPartyUrl().toString(QUrl::FullyEncoded).toUtf8();
        const QByteArray method = info.requestMethod();
        const int block = g_filter_cb(g_cb_userdata, u.constData(), fp.constData(),
                                      static_cast<int>(info.resourceType()), method.constData());
        if (block) info.block(true);
    }
};

/// image://liteauramask/<key>: opaque white with the hole rects cleared -- what
/// MultiEffect.maskSource expects (it masks by alpha).
///
/// The mask is made at a quarter of the page's size: it is drawn and uploaded
/// each time the holes change, which is every frame while a window moves over
/// a page, and a full-size one is megabytes. Stretched back over the page its
/// edges soften over a few pixels, so each hole is widened by `kMaskPad` first:
/// the soft edge then falls on the page's own picture, which the app draws
/// under it, and never on the menu or window that the hole is for.
static constexpr int kMaskScale = 4;
static constexpr double kMaskPad = 6.0;

class MaskProvider : public QQuickImageProvider {
public:
    MaskProvider() : QQuickImageProvider(QQuickImageProvider::Image) {}

    QString add(const QList<QRectF> &holes, int w, int h) {
        const int mw = qMax(1, (w + kMaskScale - 1) / kMaskScale);
        const int mh = qMax(1, (h + kMaskScale - 1) / kMaskScale);
        QImage image(mw, mh, QImage::Format_ARGB32_Premultiplied);
        image.fill(Qt::white);
        QPainter painter(&image);
        painter.setCompositionMode(QPainter::CompositionMode_Clear);
        for (const QRectF &rect : holes) {
            const QRectF wide = rect.adjusted(-kMaskPad, -kMaskPad, kMaskPad, kMaskPad);
            const int left = int(std::floor(wide.left() / kMaskScale));
            const int top = int(std::floor(wide.top() / kMaskScale));
            const int right = int(std::ceil(wide.right() / kMaskScale));
            const int bottom = int(std::ceil(wide.bottom() / kMaskScale));
            painter.fillRect(QRect(left, top, right - left, bottom - top), Qt::transparent);
        }
        painter.end();
        const QString key = QString::number(++seq_);
        images_.insert(key, image);
        order_.append(key);
        // One page is in view at a time; a small cache is plenty. Always drop
        // the *oldest* mask: QHash has no order, and evicting `constBegin()`
        // used to throw away the mask just made for the menu being opened
        // (from the 25th mask on), so the Image found nothing ("Failed to get
        // image from provider") and the whole page went blank under any menu.
        while (order_.size() > 24) images_.remove(order_.takeFirst());
        return QStringLiteral("image://liteauramask/") + key;
    }

    QImage requestImage(const QString &id, QSize *size, const QSize &) override {
        const QImage image = images_.value(id);
        if (size) *size = image.size();
        return image;
    }

private:
    QHash<QString, QImage> images_;
    QList<QString> order_; // keys, oldest first
    int seq_ = 0;
};

MaskProvider *g_masks = nullptr;

/// A filesystem-safe download name.
QString sanitize_download_name(const QString &raw) {
    QString name = raw;
    name.replace(QRegularExpression(QStringLiteral("[\\\\/:*?\"<>|\\x00-\\x1f]")),
                 QStringLiteral("_"));
    name = name.trimmed();
    while (name.startsWith(QLatin1Char('.'))) name.remove(0, 1);
    if (name.isEmpty()) name = QStringLiteral("download");
    return name.left(200);
}

/// `dir/name`, with ` (n)` inserted before the extension until it is free.
QString unique_download_path(const QString &dir, const QString &name) {
    QFileInfo info(name);
    const QString stem = info.completeBaseName().isEmpty() ? name : info.completeBaseName();
    const QString suffix = info.suffix();
    QString candidate = QDir(dir).filePath(name);
    for (int n = 1; QFileInfo::exists(candidate) && n < 10000; ++n) {
        const QString next = suffix.isEmpty()
            ? QStringLiteral("%1 (%2)").arg(stem).arg(n)
            : QStringLiteral("%1 (%2).%3").arg(stem).arg(n).arg(suffix);
        candidate = QDir(dir).filePath(next);
    }
    return candidate;
}

void notify_file_saved(const QString &path, const QString &source);

void emit_download(QWebEngineDownloadRequest *download, const QString &id, const char *kind,
                   bool incognito, bool from_app, const QString &error) {
    if (!g_download_cb || !download) return;
    QJsonObject o;
    o[QStringLiteral("id")] = id;
    o[QStringLiteral("url")] = download->url().toString();
    o[QStringLiteral("host")] = download->url().host();
    o[QStringLiteral("file")] = download->downloadFileName();
    o[QStringLiteral("path")] =
        QDir(download->downloadDirectory()).filePath(download->downloadFileName());
    o[QStringLiteral("mime")] = download->mimeType();
    o[QStringLiteral("total")] = static_cast<double>(download->totalBytes());
    o[QStringLiteral("received")] = static_cast<double>(download->receivedBytes());
    o[QStringLiteral("incognito")] = incognito;
    // A download the app view started is an app saving a copy of something, not
    // a page offering a file: the window says so in the downloads panel.
    o[QStringLiteral("source")] = from_app ? QStringLiteral("app") : QStringLiteral("page");
    QString state = QStringLiteral("downloading");
    switch (download->state()) {
    case QWebEngineDownloadRequest::DownloadRequested:
        state = QStringLiteral("requested");
        break;
    case QWebEngineDownloadRequest::DownloadInProgress:
        state = download->isPaused() ? QStringLiteral("paused") : QStringLiteral("downloading");
        break;
    case QWebEngineDownloadRequest::DownloadCompleted:
        state = QStringLiteral("completed");
        break;
    case QWebEngineDownloadRequest::DownloadCancelled:
        state = QStringLiteral("cancelled");
        break;
    case QWebEngineDownloadRequest::DownloadInterrupted:
        state = QStringLiteral("interrupted");
        break;
    }
    o[QStringLiteral("state")] = state;
    if (!error.isEmpty()) {
        o[QStringLiteral("error")] = error;
    } else if (download->state() == QWebEngineDownloadRequest::DownloadInterrupted) {
        o[QStringLiteral("error")] = download->interruptReasonString();
    }
    const QByteArray body = QJsonDocument(o).toJson(QJsonDocument::Compact);
    g_download_cb(g_cb_userdata, id.toUtf8().constData(), kind, body.constData());
    if (from_app && download->state() == QWebEngineDownloadRequest::DownloadCompleted) {
        // The fallback an app takes when it cannot write through the picker:
        // the copy is on disk, so the shell reports it like any other save.
        notify_file_saved(o.value(QStringLiteral("path")).toString(), QStringLiteral("download"));
    }
}

/// Take ownership of one download: assign an id, choose a destination, accept
/// it, and stream lifecycle events to Rust.
void handle_download(QQuickWebEngineDownloadRequest *download, bool incognito) {
    if (!download) return;
    const QString id = QStringLiteral("d%1").arg(++g_download_seq);
    // A download the app view starts is an app saving a copy of something (the
    // fallback web apps use when they cannot write through the picker); one from
    // a page view is the Browser plugin's business. The QML view type is not in
    // the public headers, so the comparison is on the pointer the scene handed
    // over (same object, same address).
    const bool from_app = g_ctx && g_ctx->app_view
            && reinterpret_cast<QObject *>(download->view()) == g_ctx->app_view;

    QString dir;
    if (incognito) {
        const QString base = g_downloads_dir.isEmpty()
            ? QDir::tempPath() + QStringLiteral("/shiny-incognito")
            : g_downloads_dir + QStringLiteral("/.incognito");
        dir = base;
    } else {
        dir = g_downloads_dir;
    }
    if (dir.isEmpty()) {
        dir = QStandardPaths::writableLocation(QStandardPaths::DownloadLocation);
    }
    QDir().mkpath(dir);

    const QString name = QFileInfo(unique_download_path(dir, sanitize_download_name(
                                                             download->downloadFileName())))
                             .fileName();
    // Qt 6.5+: directory + file name are set before accept().
    download->setDownloadDirectory(dir);
    download->setDownloadFileName(name);
    g_downloads.insert(id, download);

    emit_download(download, id, "download", incognito, from_app, QString());

    QObject::connect(download, &QWebEngineDownloadRequest::receivedBytesChanged, download,
                     [download, id, incognito, from_app]() {
                         emit_download(download, id, "progress", incognito, from_app, QString());
                     });
    QObject::connect(download, &QWebEngineDownloadRequest::totalBytesChanged, download,
                     [download, id, incognito, from_app]() {
                         emit_download(download, id, "progress", incognito, from_app, QString());
                     });
    QObject::connect(download, &QWebEngineDownloadRequest::isPausedChanged, download,
                     [download, id, incognito, from_app]() {
                         emit_download(download, id, "progress", incognito, from_app, QString());
                     });
    QObject::connect(
        download, &QWebEngineDownloadRequest::stateChanged, download,
        [download, id, incognito, from_app](QWebEngineDownloadRequest::DownloadState state) {
            const char *kind = "progress";
            if (state == QWebEngineDownloadRequest::DownloadCompleted) kind = "completed";
            else if (state == QWebEngineDownloadRequest::DownloadCancelled) kind = "cancelled";
            else if (state == QWebEngineDownloadRequest::DownloadInterrupted) kind = "interrupted";
            emit_download(download, id, kind, incognito, from_app, QString());
        });

    std::fprintf(stderr, "liteaura: download %s -> %s%s\n", name.toUtf8().constData(),
                 dir.toUtf8().constData(), from_app ? " (app)" : "");
    download->accept();
}

/// Tell the window about a file an app wrote on its own.
///
/// Embedded web apps save through the ordinary browser APIs (a save picker or an
/// anchor download) and the bytes land on disk without the app ever reporting
/// them: nothing in the shell's own state knows the file exists. The window turns
/// this into a toast carrying the real path and a files refresh, so a save made
/// inside an app shows up in the system like any other.
void notify_file_saved(const QString &path, const QString &source) {
    if (!g_ctx || !g_ctx->scene_root || path.isEmpty()) return;
    const QFileInfo info(path);
    const QDir dir(info.absolutePath());
    QJsonObject detail{
        {QStringLiteral("path"), path},
        {QStringLiteral("name"), info.fileName()},
        {QStringLiteral("dir"), info.absolutePath()},
        {QStringLiteral("dirName"), dir.dirName()},
        {QStringLiteral("source"), source},
    };
    const QString script =
        QStringLiteral("window.dispatchEvent(new CustomEvent('shiny:file-saved',{detail:%1}))")
            .arg(QString::fromUtf8(QJsonDocument(detail).toJson(QJsonDocument::Compact)));
    liteaura_qt_main_run_js(script.toUtf8().constData(), 0);
}

/// Watch for the file a chosen save path promises.
///
/// The picker hands the path back to the page and the engine writes it
/// afterwards, so poll briefly and report once the file is actually on disk. A
/// save that never materialises is only logged: the write can still be in
/// flight, and a wrong "not saved" message would be worse than silence.
void watch_app_write(const QString &path, const QString &source) {
    if (path.isEmpty() || !g_ctx || !g_ctx->scene) return;
    auto *timer = new QTimer(g_ctx->scene);
    timer->setInterval(250);
    timer->setProperty("ticks", 0);
    QObject::connect(timer, &QTimer::timeout, [timer, path, source]() {
        const int ticks = timer->property("ticks").toInt() + 1;
        timer->setProperty("ticks", ticks);
        if (QFileInfo::exists(path)) {
            timer->stop();
            timer->deleteLater();
            notify_file_saved(path, source);
        } else if (ticks > 24) {
            timer->stop();
            timer->deleteLater();
            std::fprintf(stderr, "liteaura: app save %s never appeared\n",
                         path.toUtf8().constData());
        }
    });
    timer->start();
}

/// Install the interceptor and the download handler on a profile.
void install_profile_services(QQuickWebEngineProfile *profile, bool incognito) {
    profile->setUrlRequestInterceptor(new ShinyRequestInterceptor());
    QObject::connect(profile, &QQuickWebEngineProfile::downloadRequested, profile,
                     [incognito](QQuickWebEngineDownloadRequest *download) {
                         handle_download(download, incognito);
                     });
}

// Window configuration, set before the shell starts.
QString g_window_title = QStringLiteral("liteaura");
int g_window_width = 1280;
int g_window_height = 860;
int g_window_fullscreen = 0;

// The shell's own strings, from the shared catalogues (see `src/i18n.rs`).
QHash<QString, QString> g_strings;

/// A translated shell string, or the English literal when the catalogue has
/// no entry (an older catalogue, or a language that does not ship one).
QString tr_key(const char *key, const char *fallback) {
    return g_strings.value(QString::fromUtf8(key), QString::fromUtf8(fallback));
}

void emit_view(const QString &id, const char *kind, const QString &payload) {
    if (g_ctx && g_ctx->view_cb) {
        g_ctx->view_cb(g_ctx->userdata, id.toUtf8().constData(), kind,
                       payload.toUtf8().constData());
    }
}

/// The JavaScript injected before any page script runs.
///
/// `window.ipc` must exist from the first line of the document, because the
/// app's modules read it during import (plugins/browser/web/plugin.js). The
/// QWebChannel handshake is asynchronous, so `postMessage` starts as a queue
/// and is re-pointed once the channel opens.
QString bootstrap_script(const QString &qwebchannel_js) {
    return qwebchannel_js + QStringLiteral(R"JS(
(function () {
  // What this shell can do for the app: `print` is HTML to PDF (the PDF
  // editor); the view* flags are the page-view ops the Browser uses for find,
  // zoom and print, and `viewShortcuts` the key filter that forwards the keys
  // a focused page would eat as `shortcut` view events.
  window.__liteauraCaps = Object.assign(window.__liteauraCaps || {}, {
    print: true, viewFind: true, viewZoom: true, viewPrint: true, viewShortcuts: true,
    viewSnapshot: true,
    // An interface update can be prepared in a second view behind the lock
    // screen and swapped in unseen (`liteaura:stage`, see `stageBegin`).
    stage: true
  });
  if (window.ipc) return;
  var queue = [];
  window.ipc = { postMessage: function (s) { queue.push(String(s)); } };
  // Only the top-level frame gets the WebChannel transport; in a subframe the
  // queue simply stays local (nothing there needs to reach the shell).
  if (typeof qt === 'undefined' || !qt.webChannelTransport) return;
  new QWebChannel(qt.webChannelTransport, function (channel) {
    var target = channel.objects.ipc;
    window.ipc = { postMessage: function (s) { target.postMessage(String(s)); } };
    while (queue.length) target.postMessage(queue.shift());
  });
})();
)JS");
}

QString load_qwebchannel_js() {
    QFile file(QStringLiteral(":/qtwebchannel/qwebchannel.js"));
    if (!file.open(QIODevice::ReadOnly)) {
        std::fprintf(stderr, "liteaura: could not open :/qtwebchannel/qwebchannel.js\n");
        return {};
    }
    return QString::fromUtf8(file.readAll());
}

/// Name filters for the file dialog from the `accept` attribute's MIME types.
QStringList mime_filters(const QStringList &mime_types) {
    QStringList filters;
    for (const QString &mime : mime_types) {
        if (mime == QLatin1String("image/*")) {
            filters << tr_key("qt.filter.images", "Images (*.png *.jpg *.jpeg *.gif *.webp *.bmp *.svg *.avif)");
        } else if (mime == QLatin1String("video/*")) {
            filters << tr_key("qt.filter.videos", "Videos (*.mp4 *.webm *.mkv *.mov *.avi)");
        } else if (mime == QLatin1String("audio/*")) {
            filters << tr_key("qt.filter.audio", "Audio (*.mp3 *.ogg *.wav *.flac *.m4a *.opus)");
        } else if (mime == QLatin1String("application/pdf")) {
            filters << tr_key("qt.filter.pdf", "PDF (*.pdf)");
        } else if (mime == QLatin1String("text/*")) {
            filters << tr_key("qt.filter.text", "Text (*.txt *.md *.csv *.json *.html)");
        } else if (mime.contains(QLatin1Char('/'))) {
            filters << tr_key("qt.filter.any", "%1 (*)").arg(mime);
        }
    }
    filters << tr_key("qt.filter.allFiles", "All files (*)");
    return filters;
}

/// The scene: the app view, the page layer, the mask image and the helpers the
/// shim calls. Kept as a string so the build needs no qrc/rcc step.
///
/// Every storage/cookie setting lives on the profile itself, so it is in place
/// before the profile is first used. Qt refuses to change the storage backend of
/// a profile that has already loaded something: it warns that the storage name is
/// empty, then switches the profile from off-the-record to disk-based, which can
/// drop the store the session cookie landed in. The app view is therefore
/// navigated from `Shell.setProfiles` — i.e. only after the request interceptor
/// and the download handler are installed — and not from a binding evaluated
/// while the scene is still being built.
/// The page tooltip (a `title`), replacing QtWebEngine's stock delegate: a
/// rounded panel with a hairline border instead of Qt's square box. WebEngine
/// looks each delegate up by file name in every `QtWebEngine/ControlsDelegates`
/// folder on the engine's import path, first match wins, so this one file
/// shadows only the tooltip (see `install_tooltip_delegate`). Its colours are
/// the window palette's tooltip roles, set from the app theme by
/// `liteaura_qt_set_tooltip_colors`.
const char *kToolTipQml = R"QML(
import QtQuick
import QtQuick.Controls

ToolTip {
    id: tip
    objectName: "toolTip"
    delay: 700
    timeout: 4000
    topPadding: 5
    bottomPadding: 5
    leftPadding: 10
    rightPadding: 10
    margins: 6
    font.pixelSize: 13
    contentItem: Text {
        text: tip.text
        font: tip.font
        color: tip.palette.toolTipText
        wrapMode: Text.Wrap
    }
    background: Rectangle {
        radius: 8
        color: tip.palette.toolTipBase
        border.width: 1
        border.color: tip.palette.dark
    }
    enter: Transition { NumberAnimation { property: "opacity"; from: 0; to: 1; duration: 120 } }
    exit: Transition { NumberAnimation { property: "opacity"; from: 1; to: 0; duration: 90 } }
}
)QML";

/// Write `kToolTipQml` under the user's runtime folder and put that folder
/// first on the scene's import path, before any page asks for a tooltip.
static void install_tooltip_delegate(QQmlEngine *engine) {
    QString base = QStandardPaths::writableLocation(QStandardPaths::RuntimeLocation);
    if (base.isEmpty()) base = QDir::tempPath();
    const QString root = base + QStringLiteral("/liteaura-qml");
    const QString dir = root + QStringLiteral("/QtWebEngine/ControlsDelegates");
    if (!QDir().mkpath(dir)) return;
    QFile file(dir + QStringLiteral("/ToolTip.qml"));
    if (!file.open(QIODevice::WriteOnly | QIODevice::Truncate)) return;
    file.write(kToolTipQml);
    file.close();
    engine->addImportPath(root);
}

const char *kSceneQml = R"QML(
pragma ComponentBehavior: Bound
import QtQuick
import QtWebEngine
import QtWebChannel

Item {
    id: root

    // Profiles are fully configured before first use: storage name, then the
    // off-the-record flag, then the disk paths — set in that order from
    // `Shell.setProfiles`, because the order is load-bearing (see the comment
    // above kSceneQml). Only the User-Agent is a plain property here.
    // (Keep QML comments free of quotes: moc scans this raw string literally.)
    WebEngineProfile {
        id: appProfile
        httpUserAgent: shell.userAgent
    }
    WebEngineProfile {
        id: otrProfile
        storageName: "liteaura-otr"
        offTheRecord: true
        httpUserAgent: shell.userAgent
        // No cache/storage/cookie setters here on purpose: any persistent
        // storage setting flips an off-the-record profile to disk-based, which
        // would make an incognito tab keep its cookies after all.
    }

    WebEngineView {
        id: appView
        objectName: "appView"
        anchors.fill: parent
        profile: appProfile
        // The app's base canvas, painted before the page's own first frame and
        // during the auth redirect. Without it the engine shows white first,
        // which reads as a broken boot rather than the glitch splash.
        backgroundColor: "#07080a"
        url: shell.appUrl
        onTitleChanged: shell.viewTitle("main", title)
        onUrlChanged: shell.viewUrl("main", url)
        onLoadingChanged: (info) => shell.viewLoad("main", info.status)
        onRenderProcessTerminated: (status, code) => shell.viewCrashed("main", status, code)
        onNewWindowRequested: (request) => shell.newWindow("main", request.requestedUrl)
        onNavigationRequested: (request) => {
            if (request.isMainFrame && !shell.isAppOrigin(request.url)) request.reject();
            else request.accept();
        }
        onJavaScriptConsoleMessage: (level, message, line, source) => shell.consoleMessage(level, message, line, source)
        onPermissionRequested: (permission) => { if (shell.allowPermission(permission.permissionType, permission.origin)) permission.grant(); else permission.deny(); }
        onFileSystemAccessRequested: (request) => {
            // First-party apps may hold local files: the picker path is granted
            // by the engine itself, anything else is the shell's call. Every
            // other origin is refused, which is also the engine's default.
            const allowed = shell.isAppOrigin(request.origin)
            shell.logNote("fs-access", request.origin + " flags=" + request.accessFlags + (allowed ? " allow" : " deny"))
            if (allowed) request.accept(); else request.reject()
        }
        onContextMenuRequested: (request) => {
            // The app's own HTML menus own every right-click in the shell: the
            // web side preventDefaults them, so a request arriving here is a
            // renderer path the DOM did not cover. Accept it silently -- a
            // native Qt menu must never appear over the app.
            request.accepted = true
        }
        onFileDialogRequested: (request) => shell.fileDialog(request.mode, request.acceptedMimeTypes, request.defaultFileName, request)
        onFullScreenRequested: (request) => request.accept()
        webChannel: shell.appChannel
    }

    Item { id: pagesLayer; objectName: "pagesLayer"; anchors.fill: parent }

    // An interface update behind the lock screen, never seen. The app asks
    // (liteaura:stage); a second view loads the new version, in stage mode
    // it shows only the lock screen, underneath the app view. When it says
    // it is painted it is raised over the app view, which reloads below it;
    // when the reloaded app has its own lock up again the stage goes away.
    // At no point is anything but a live lock screen on the glass.
    property var stageView: null
    property bool stageRaised: false
    Component {
        id: stageComponent
        WebEngineView {
            anchors.fill: parent
            profile: appProfile
            backgroundColor: "#07080a"
            // A stand-in: it takes no input and makes no sound.
            enabled: false
            audioMuted: true
            webChannel: shell.stageChannel
            onNavigationRequested: (request) => {
                if (request.isMainFrame && !shell.isAppOrigin(request.url)) request.reject();
                else request.accept();
            }
            onContextMenuRequested: (request) => { request.accepted = true }
            onRenderProcessTerminated: (status, code) => root.stageEnd()
        }
    }
    Timer {
        id: stageTimeout
        // A stage that never gets ready, or an app that never comes back
        // locked, must not leave a stand-in over the screen.
        interval: 25000
        onTriggered: {
            shell.logNote("stage", root.stageRaised ? "the app did not come back in time" : "not ready in time")
            root.stageEnd()
        }
    }
    // The pointer is over a page, at this point of the scene. The app gets
    // no pointer events from there, not even a last one on the way out, so
    // a bar it had brought up from the edge would stay up over the page.
    function pointerOnPage(x, y) {
        appView.runJavaScript(shell.pointerScript(x / appView.zoomFactor, y / appView.zoomFactor));
    }

    function stageBegin() {
        if (stageView) return;
        stageView = stageComponent.createObject(root, { z: -1, zoomFactor: appView.zoomFactor });
        if (!stageView) return;
        applyScripts(stageView);
        stageRaised = false;
        stageTimeout.restart();
        shell.logNote("stage", "preparing the update behind the lock screen")
        stageView.url = shell.stageUrl();
    }
    function stageReady() {
        if (!stageView || stageRaised) return;
        stageRaised = true;
        stageView.z = 1000;
        stageTimeout.restart();
        shell.logNote("stage", "ready, the app reloads underneath")
        appView.reload();
    }
    function stageAppReady() {
        if (!stageRaised) return;
        shell.logNote("stage", "the app is back, done")
        stageEnd();
    }
    function stageAbort() {
        if (stageView && !stageRaised) stageEnd();
    }
    function stageEnd() {
        stageTimeout.stop();
        stageRaised = false;
        if (stageView) {
            stageView.destroy();
            stageView = null;
            appView.forceActiveFocus();
        }
    }

    // A page that opens a sized window (sign-in popups, OAuth consent) gets a
    // real popup here instead of a Browser tab: window.opener and window.close
    // only work between pages of one browsing context, and the account flow
    // hands the code back to the opener and closes itself. Normal target blank
    // links keep opening as Browser tabs through shell.newWindow.
    Component {
        id: popupComponent
        Item {
            id: popupFrame
            property var parentView: null
            property var browserProfile: null
            property alias webView: popupWeb
            visible: !parentView || parentView.visible
            z: 100000

            function dismiss() {
                popupWeb.stop()
                Qt.callLater(function () { popupFrame.destroy() })
            }

            Rectangle {
                anchors.fill: parent
                color: "#ffffff"
                border.color: "#484a52"
                border.width: 1
                radius: 10
            }
            Rectangle {
                id: popupHeader
                anchors.top: parent.top
                anchors.left: parent.left
                anchors.right: parent.right
                height: 34
                color: "#1b1d24"
                radius: 10
                Text {
                    anchors.left: parent.left
                    anchors.leftMargin: 14
                    anchors.right: popupClose.left
                    anchors.rightMargin: 10
                    anchors.verticalCenter: parent.verticalCenter
                    text: popupWeb.title.length > 0 ? popupWeb.title : qsTr("Sign in")
                    color: "#ececf0"
                    font.pixelSize: 13
                    elide: Text.ElideRight
                }
                Rectangle {
                    id: popupClose
                    width: 26
                    height: 26
                    radius: 13
                    anchors.right: parent.right
                    anchors.rightMargin: 6
                    anchors.verticalCenter: parent.verticalCenter
                    color: popupCloseArea.containsMouse ? "#c9474d" : "transparent"
                    Text {
                        anchors.centerIn: parent
                        text: "\u2715"
                        color: "#ececf0"
                        font.pixelSize: 14
                    }
                    MouseArea {
                        id: popupCloseArea
                        anchors.fill: parent
                        hoverEnabled: true
                        onClicked: popupFrame.dismiss()
                    }
                }
            }
            WebEngineView {
                id: popupWeb
                anchors.top: popupHeader.bottom
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                anchors.margins: 1
                profile: popupFrame.browserProfile
                backgroundColor: "#ffffff"
                settings.playbackRequiresUserGesture: false
                settings.fullScreenSupportEnabled: true
                settings.javascriptCanOpenWindows: true
                onWindowCloseRequested: popupFrame.dismiss()
                onNewWindowRequested: (request) => root.openPopup(request, popupWeb)
                onJavaScriptConsoleMessage: (level, message, line, source) => shell.consoleMessage(level, message, line, source)
                onPermissionRequested: (permission) => permission.deny()
                onContextMenuRequested: (request) => { request.accepted = true }
                onFileDialogRequested: (request) => shell.fileDialog(request.mode, request.acceptedMimeTypes, request.defaultFileName, request)
                // A video in a sign-in popup fills the popup, nothing more.
                onFullScreenRequested: (request) => request.accept()
            }
        }
    }

    Image {
        id: maskImage
        objectName: "maskImage"
        visible: false
        asynchronous: false
        cache: false
        // Drawn at a quarter of the page's size and stretched over it.
        fillMode: Image.Stretch
        smooth: true
        source: ""
    }

    /// Open `request` as an in-kiosk popup over `opener`, preserving the
    /// browsing context so the page can post back to its opener and close.
    function openPopup(request, opener) {
        if (!request) return;
        const rect = request.requestedGeometry;
        let width = rect && rect.width >= 240 ? Math.round(rect.width) : 520;
        let height = rect && rect.height >= 240 ? Math.round(rect.height) : 640;
        width = Math.max(320, Math.min(width, root.width - 32));
        height = Math.max(360, Math.min(height, root.height - 32));
        let left = 0;
        let top = 0;
        let areaWidth = root.width;
        let areaHeight = root.height;
        if (opener) {
            left = opener.x;
            top = opener.y;
            areaWidth = opener.width;
            areaHeight = opener.height;
        }
        let x = Math.round(left + (areaWidth - width) / 2);
        let y = Math.round(top + (areaHeight - height) / 2);
        x = Math.max(8, Math.min(x, root.width - width - 8));
        y = Math.max(8, Math.min(y, root.height - height - 8));
        const frame = popupComponent.createObject(pagesLayer, {
            parentView: opener,
            browserProfile: opener ? opener.profile : appProfile,
            x: x,
            y: y,
            width: width,
            height: height,
        });
        if (!frame) return;
        request.openIn(frame.webView);
        frame.webView.forceActiveFocus();
        shell.logNote("popup", (request.requestedUrl ? request.requestedUrl.toString() : "") + " " + width + "x" + height);
    }

    /// A new window asked for by a page: sized or sign-in windows become a
    /// popup, every other one remains a Browser tab.
    function routeNewWindow(request, opener) {
        if (!request) return;
        const rect = request.requestedGeometry;
        const sized = rect && rect.width >= 200 && rect.height >= 200;
        const url = request.requestedUrl ? request.requestedUrl.toString() : "";
        // Hosts only: a URL literal here would carry a slash pair that moc
        // reads as a comment even inside the raw string.
        const signIn = url.indexOf("accounts.google.com/") >= 0
            || url.indexOf("claude.ai/login/popup-google-auth") >= 0
            || url.indexOf("appleid.apple.com/") >= 0;
        if (sized || signIn) {
            root.openPopup(request, opener);
        } else {
            shell.newWindow(opener && opener.pageId ? opener.pageId : "main", url);
        }
    }

    function applyScripts(view) {
        var sources = shell.scriptSources();
        var list = [];
        for (var i = 0; i < sources.length; ++i) {
            list.push({
                name: sources[i].name,
                sourceCode: sources[i].source,
                injectionPoint: WebEngineScript.DocumentCreation,
                worldId: WebEngineScript.MainWorld,
                runsOnSubFrames: true
            });
        }
        view.userScripts.collection = list;
    }

    function pageAction(id, name) {
        var view = shell.pageItem(id);
        if (view) view.triggerWebAction(WebEngineView[name]);
    }

    function pageFind(id, text, flags) {
        var view = shell.pageItem(id);
        if (view) view.findText(text, flags);
    }

    function pagePrint(id, path, sizeId) {
        var view = shell.pageItem(id);
        if (!view) return false;
        view.printToPdf(path, sizeId);
        return true;
    }

    function pageJs(id, token, script) {
        var view = shell.pageItem(id);
        if (!view) return;
        view.runJavaScript(script, function (result) {
            shell.pageJsResult(id, token, result === undefined ? "" : String(result));
        });
    }

    function runJs(script, id) {
        appView.runJavaScript(script, function (result) {
            shell.jsResult(id, typeof result === "string" ? result : JSON.stringify(result));
        });
    }

    Component.onCompleted: {
        shell.setProfiles(appProfile, otrProfile, maskImage, appView);
        applyScripts(appView);
        // The app plays TTS/radio/YouTube without a click on some paths, and
        // full-screen video is allowed; the app's window never parses the UA.
        appView.settings.playbackRequiresUserGesture = false;
        appView.settings.fullScreenSupportEnabled = true;
        appView.settings.javascriptCanOpenWindows = true;
    }
}
)QML";

/// One page: a WebEngineView item whose holes come from the shell, wired to the
/// same callbacks as the app view but with no privileged IPC bridge.
const char *kPageQml = R"QML(
import QtQuick
import QtQuick.Effects
import QtWebEngine
import QtWebChannel

WebEngineView {
    id: view
    property string pageId: ""
    // The scene root, so a new-window request can become a real popup in the
    // same QML context. Null only in the unit-test component.
    property var sceneRoot: null
    // Where the pointer is over this page, told to the app a few times a
    // second: the app gets no pointer events from here, so it could not
    // tell that the pointer left a bar it had brought up from the edge.
    HoverHandler {
        id: pageHover
        onHoveredChanged: view.tellPointer()
        onPointChanged: if (!pageTell.running) pageTell.start()
    }
    Timer { id: pageTell; interval: 100; onTriggered: view.tellPointer() }
    property point toldPointer: Qt.point(-1, -1)
    function tellPointer() {
        if (!pageHover.hovered) { toldPointer = Qt.point(-1, -1); return; }
        var at = pageHover.point.scenePosition;
        if (!sceneRoot || (Math.abs(at.x - toldPointer.x) < 1 && Math.abs(at.y - toldPointer.y) < 1)) return;
        toldPointer = Qt.point(at.x, at.y);
        sceneRoot.pointerOnPage(at.x, at.y);
    }
    objectName: "pageView"
    visible: false
    backgroundColor: "#ffffff"
    // Hiding a page must not suspend one the user can still hear: a Frozen
    // page has most HTML task sources suspended, so audio and video stop (a
    // background YouTube tab goes quiet). Whether a hidden page may be frozen
    // is therefore the engine's call, not the shell's -- recommendedState
    // stays Active while the page is playing audio or otherwise busy, and
    // recentlyAudible is the same guard from the media side. Discarded is
    // never taken: it would reload the page and lose its state.
    lifecycleState: (!visible && !recentlyAudible
                     && recommendedState !== WebEngineView.LifecycleState.Active)
        ? WebEngineView.LifecycleState.Frozen
        : WebEngineView.LifecycleState.Active
    onTitleChanged: shell.viewTitle(pageId, title)
    onUrlChanged: shell.viewUrl(pageId, url)
    onIconChanged: shell.viewIcon(pageId, icon)
    onLoadingChanged: (info) => { applyZoom(); shell.viewLoad(pageId, info.status) }
    onRenderProcessTerminated: (status, code) => shell.viewCrashed(pageId, status, code)
    onNewWindowRequested: (request) => {
        if (sceneRoot) sceneRoot.routeNewWindow(request, view);
        else shell.newWindow(pageId, request.requestedUrl);
    }
    onJavaScriptConsoleMessage: (level, message, line, source) => shell.consoleMessage(level, message, line, source)
    onPermissionRequested: (permission) => { if (shell.allowPermission(permission.permissionType, permission.origin)) permission.grant(); else permission.deny(); }
    onContextMenuRequested: (request) => {
        // A menu over a page is the app's own menu too: the request goes to
        // the web layer, which opens it over the native view (the mask holes
        // keep it visible). position is local to this item, like the widgets
        // QWebEngineView.
        shell.pageContextMenu(pageId, request.position.x, request.position.y, request.linkUrl, request.isContentEditable, request.selectedText)
        request.accepted = true
    }
    onFileDialogRequested: (request) => shell.fileDialog(request.mode, request.acceptedMimeTypes, request.defaultFileName, request)
    // A page's own fullscreen (a video player's button, the F key on YouTube).
    // An unanswered request is refused, which is why those buttons did
    // nothing: accept it, so the element fills this view, and tell the app,
    // whose Browser window then takes the whole screen around it. Leaving
    // (the player's button, Escape in the page) comes through here too.
    onFullScreenRequested: (request) => {
        request.accept();
        shell.viewFullScreen(pageId, request.toggleOn);
    }
    settings.playbackRequiresUserGesture: false
    settings.fullScreenSupportEnabled: true
    settings.javascriptCanOpenWindows: true
    // No settings.forceDarkMode: that is Chromium's automatic dark mode, which
    // inverts a page's colours and still reports `prefers-color-scheme: light`.
    // Pages learn the app theme from `preferredColorScheme` instead (see
    // `apply_page_color_scheme`), so a site uses its own dark style or none.
    // Browsed pages follow the interface scale, like the app view itself.
    // Assigned rather than bound: Chromium keeps zoom per host and may reset
    // it on a cross-site navigation, so it is re-applied on every load too
    // (setting an unchanged value would not re-trigger a binding).
    // userZoom is the page zoom the Browser asks for (the zoom view op), on
    // top of the interface scale.
    property real userZoom: 1.0
    onUserZoomChanged: applyZoom()
    function applyZoom() {
        var wanted = shell.pageZoom * userZoom;
        if (Math.abs(zoomFactor - wanted) > 0.0001) zoomFactor = wanted;
    }
    Component.onCompleted: applyZoom()
    // Find in page (the find view op) and print to PDF (the print view op)
    // report back through the shell as view events.
    onFindTextFinished: (result) => shell.viewFind(pageId, result.numberOfMatches, result.activeMatch)
    onPdfPrintingFinished: (filePath, success) => shell.viewPrinted(pageId, filePath, success)
    Connections { target: shell; function onPageZoomChanged() { view.applyZoom() } }
    layer.enabled: false
    layer.effect: MultiEffect { maskEnabled: true; maskSource: shell.maskItem }
}
)QML";

/// The Touch Bar surface's hooks (defined with the surface, below the Shell).
void bar_wake(int burst_ms);
void bar_title_changed(const QString &title);
void bar_crashed();

/// The Touch Bar surface: an app page the shell renders off screen and hands
/// to Rust frame by frame (`liteaura_qt_bar_create`). It lives in the scene, to
/// the left of the window where nothing shows it, and uses the app profile, so
/// it shares the session and can talk to the app view over a BroadcastChannel.
/// It never takes focus: touches reach it as script calls, not Qt events.
const char *kBarQml = R"QML(
import QtQuick
import QtWebEngine

WebEngineView {
    id: bar
    objectName: "barView"
    backgroundColor: "#000000"
    activeFocusOnPress: false
    focus: false
    zoomFactor: 1.0
    onTitleChanged: shell.barTitle(title)
    // Chromium keeps zoom per host and the app view scales the same host, so
    // the bar puts its own zoom back after every load.
    onLoadingChanged: (info) => { if (zoomFactor !== 1.0) zoomFactor = 1.0; shell.barTitle("load") }
    onRenderProcessTerminated: (status, code) => shell.barCrashed()
    onNavigationRequested: (request) => {
        if (request.isMainFrame && !shell.isAppOrigin(request.url)) request.reject();
        else request.accept();
    }
    onNewWindowRequested: (request) => {}
    onJavaScriptConsoleMessage: (level, message, line, source) => shell.consoleMessage(level, message, line, source)
    onContextMenuRequested: (request) => { request.accepted = true }
    onPermissionRequested: (permission) => permission.deny()
    settings.playbackRequiresUserGesture: false
    function evaluate(script) { runJavaScript(script) }
}
)QML";

/// Everything the scene calls back into. One instance, exposed as `shell`.
class Shell : public QObject {
    Q_OBJECT
    /// The app URL. Empty until `setProfiles` has configured and serviced the
    /// profiles; the scene binds the app view's `url` to it, so the first load
    /// starts only once everything is in place.
    Q_PROPERTY(QUrl appUrl READ appUrl NOTIFY appUrlChanged)
    Q_PROPERTY(QString storagePath READ storagePath CONSTANT)
    Q_PROPERTY(QString cachePath READ cachePath CONSTANT)
    Q_PROPERTY(QString userAgent READ userAgent CONSTANT)
    Q_PROPERTY(QObject *appBridge READ appBridge CONSTANT)
    Q_PROPERTY(QObject *childBridge READ childBridge CONSTANT)
    Q_PROPERTY(QObject *maskItem READ maskItem CONSTANT)
    Q_PROPERTY(QObject *appChannel READ appChannel CONSTANT)
    Q_PROPERTY(QObject *stageChannel READ stageChannel CONSTANT)
    /// The interface scale (`liteaura_qt_main_zoom`): every page view takes it as
    /// its zoom, so browsed pages scale with the app around them.
    Q_PROPERTY(double pageZoom READ pageZoom NOTIFY pageZoomChanged)

signals:
    /// Emitted when `set_app_url` hands the scene its first URL. Declared before
    /// the setters on purpose: moc parses the class in one pass and rejects
    /// `emit` of a signal it has not seen yet.
    void appUrlChanged();
    void pageZoomChanged();

public:
    QUrl appUrl() const { return app_url_; }
    QString storagePath() const { return storage_path_; }
    QString cachePath() const { return cache_path_; }
    QString userAgent() const { return user_agent_; }
    QObject *appBridge() const { return app_bridge_; }
    QObject *childBridge() const { return child_bridge_; }
    QObject *maskItem() const { return mask_item_; }
    QObject *appChannel() const { return app_channel_; }
    QObject *stageChannel() const { return stage_channel_; }
    /// The app in stage mode: it shows only the lock screen.
    Q_INVOKABLE QUrl stageUrl() const {
        return g_app_origin.resolved(QUrl(QStringLiteral("/?stage=1")));
    }
    double pageZoom() const { return page_zoom_; }
    void set_page_zoom(double factor) {
        if (page_zoom_ == factor) return;
        page_zoom_ = factor;
        emit pageZoomChanged();
    }

    void set_app_url(const QUrl &url) {
        if (app_url_ == url) return;
        app_url_ = url;
        emit appUrlChanged();
    }
    void set_storage(const QString &storage, const QString &cache) {
        storage_path_ = storage;
        cache_path_ = cache;
    }
    void set_user_agent(const QString &agent) { user_agent_ = agent; }
    void set_bridges(QObject *app_bridge, QObject *child_bridge) {
        app_bridge_ = app_bridge;
        child_bridge_ = child_bridge;
    }
    void set_app_channel(QObject *channel) { app_channel_ = channel; }
    void set_stage_channel(QObject *channel) { stage_channel_ = channel; }

    /// {name, source} for the bootstrap and every injected script.
    ///
    /// The ad-filter scriptlet is left out while the shield is off — it is the
    /// only injected script whose absence costs nothing but ads.
    Q_INVOKABLE QVariantList scriptSources() const {
        QVariantList list;
        if (g_ctx && !g_ctx->bootstrap.isEmpty()) {
            list.append(QVariantMap{{QStringLiteral("name"), QStringLiteral("liteaura:ipc")},
                                    {QStringLiteral("source"), g_ctx->bootstrap}});
        }
        for (const InjectedScript &script : g_pending_scripts) {
            if (!g_filter_scripts && script.name == QLatin1String(kFilterScriptName)) continue;
            list.append(QVariantMap{{QStringLiteral("name"), script.name},
                                    {QStringLiteral("source"), script.source}});
        }
        return list;
    }

    Q_INVOKABLE bool isAppOrigin(const QUrl &url) const { return is_app_origin(url); }

    Q_INVOKABLE QObject *pageItem(const QString &id) const {
        return g_ctx ? g_ctx->children.value(id, nullptr) : nullptr;
    }

    /// The profiles, the mask image and the app view, handed over by the scene.
    Q_INVOKABLE void setProfiles(QObject *profile, QObject *otr, QObject *mask_image,
                                 QObject *app_view) {
        if (!g_ctx) return;
        g_ctx->profile = qobject_cast<QQuickWebEngineProfile *>(profile);
        g_ctx->otr_profile = qobject_cast<QQuickWebEngineProfile *>(otr);
        g_ctx->mask_image = mask_image;
        g_ctx->app_view = app_view;
        mask_item_ = mask_image;
        install_profile_services(g_ctx->profile, /*incognito=*/false);
        if (g_ctx->otr_profile) install_profile_services(g_ctx->otr_profile, /*incognito=*/true);
        // Order matters here, and it is deterministic because this is C++ and not
        // a set of QML properties: the storage name must be registered *before*
        // the off-the-record flag is cleared (Qt warns and can drop the store when
        // that switch happens with an empty name), and the cache path has to land
        // before the cache type (setting the type resets the path). All of it
        // happens before the app view is pointed anywhere, so no load can race it.
        if (g_ctx->profile) {
            g_ctx->profile->setStorageName(QStringLiteral("liteaura"));
            g_ctx->profile->setOffTheRecord(false);
            g_ctx->profile->setPersistentStoragePath(storage_path_);
            g_ctx->profile->setCachePath(cache_path_);
            g_ctx->profile->setHttpCacheType(QQuickWebEngineProfile::DiskHttpCache);
            g_ctx->profile->setPersistentCookiesPolicy(
                QQuickWebEngineProfile::ForcePersistentCookies);
        }
        std::printf("liteaura: user agent   %s\n", user_agent_.toUtf8().constData());
        // First load of the app view. Deliberately here and not in the QML:
        // the profile must be fully configured (storage, cookies, UA, request
        // interceptor) before the first request, which is also what keeps the
        // session cookie durable across a reload.
        set_app_url(g_app_origin);
    }

    /// The Touch Bar page changed its title: its way of saying that it has
    /// something new to show (see `bar_title_changed`).
    Q_INVOKABLE void barTitle(const QString &title) { bar_title_changed(title); }
    Q_INVOKABLE void barCrashed() { bar_crashed(); }

    Q_INVOKABLE void viewTitle(const QString &id, const QString &title) {
        emit_view(id, "title", title);
    }
    Q_INVOKABLE void viewUrl(const QString &id, const QUrl &url) {
        emit_view(id, "url", url.toString());
    }
    /// The page's icon changed. WebEngineView hands it as
    /// `image://favicon/<address>`: the plugin gets the address itself (http
    /// or https only), or an empty string when the page has none.
    Q_INVOKABLE void viewIcon(const QString &id, const QUrl &icon) {
        QString address = icon.toString();
        const QString prefix = QStringLiteral("image://favicon/");
        if (address.startsWith(prefix)) address = address.mid(prefix.size());
        if (!address.startsWith(QLatin1String("https://")) && !address.startsWith(QLatin1String("http://")))
            address.clear();
        emit_view(id, "icon", address);
    }
    Q_INVOKABLE void viewLoad(const QString &id, int status) {
        // WebEngineView: 0 started, 1 stopped, 2 succeeded, 3 failed.
        const char *phase = "started";
        if (status == 2) phase = "finished";
        else if (status == 3 || status == 1) phase = "failed";
        emit_view(id, "load", QString::fromLatin1(phase));
        if (id == QLatin1String("main") && status == 2) maybe_probe();
    }
    /// A page entered or left its own fullscreen (`onFullScreenRequested`).
    Q_INVOKABLE void viewFullScreen(const QString &id, bool on) {
        if (on) g_page_fullscreen.insert(id);
        else g_page_fullscreen.remove(id);
        emit_view(id, "fullscreen", on ? QStringLiteral("on") : QStringLiteral("off"));
    }
    /// One find step finished: how many matches, and which one is active
    /// (1-based, 0 for none).
    Q_INVOKABLE void viewFind(const QString &id, int count, int active) {
        const QJsonObject result{
            {QStringLiteral("count"), count},
            {QStringLiteral("index"), active},
        };
        emit_view(id, "find", QString::fromUtf8(QJsonDocument(result).toJson(QJsonDocument::Compact)));
    }
    /// A print-to-PDF finished (the print view op).
    Q_INVOKABLE void viewPrinted(const QString &id, const QString &path, bool ok);
    Q_INVOKABLE void viewCrashed(const QString &id, int status, int code) {
        emit_view(id, "crashed", QStringLiteral("%1,%2").arg(status).arg(code));
    }
    Q_INVOKABLE void newWindow(const QString &id, const QUrl &url) {
        emit_view(id, "new-window", url.toString());
    }
    Q_INVOKABLE void consoleMessage(int level, const QString &message, int line,
                                    const QString &source) {
        const char *tag = "log";
        if (level == 1) tag = "info";
        else if (level == 2) tag = "warn";
        else if (level == 3) tag = "error";
        std::fprintf(stderr, "liteaura: console[%s] %s:%d %s\n", tag, source.toUtf8().constData(),
                     line, message.toUtf8().constData());
    }

    /// The old QWebEnginePage permission policy: the app's own origin gets
    /// capture devices, clipboard reads and the position the HUD's weather,
    /// the clock's timezone and the traveler GPS all resolve from; a browsed
    /// page does not.
    Q_INVOKABLE bool allowPermission(int type, const QUrl &origin) const {
        const auto kind = static_cast<QWebEnginePermission::PermissionType>(type);
        using Kind = QWebEnginePermission::PermissionType;
        const bool capture = kind == Kind::MediaAudioCapture || kind == Kind::MediaVideoCapture ||
                             kind == Kind::MediaAudioVideoCapture;
        const bool clipboard = kind == Kind::ClipboardReadWrite;
        const bool geolocation = kind == Kind::Geolocation;
        return is_app_origin(origin) && (capture || clipboard || geolocation);
    }

    /// A context menu request from a page view: forwarded to the web layer,
    /// which opens the app's own menu over the page (the mask holes keep it
    /// visible and clickable). `x`/`y` are local to the view item -- the same
    /// space as in the widgets QWebEngineView -- and the page side adds its
    /// frame origin and divides by the device ratio before placing the menu.
    Q_INVOKABLE void pageContextMenu(const QString &id, qreal x, qreal y, const QUrl &link_url,
                                     bool editable, const QString &selection) {
        const QJsonObject menu{
            {QStringLiteral("x"), x},
            {QStringLiteral("y"), y},
            {QStringLiteral("linkUrl"), link_url.toString()},
            {QStringLiteral("editable"), editable},
            {QStringLiteral("selection"), selection},
        };
        emit_view(id, "context-menu",
                  QString::fromUtf8(QJsonDocument(menu).toJson(QJsonDocument::Compact)));
    }

    /// The file pickers the app's plugins use (`web/js/files.js` pickFiles,
    /// image import, uploads) and the ones a page requests.
    ///
    /// A save an embedded web app starts arrives here too: the engine routes
    /// `showSaveFilePicker` through this dialog and writes the file itself once
    /// the path is handed back, which is why the chosen path is watched.
    Q_INVOKABLE void fileDialog(int mode, const QStringList &mime_types,
                                const QString &default_name, QObject *request) {
        if (!request || !g_ctx) return;
        std::fprintf(stderr, "liteaura: file dialog mode=%d name=%s\n", mode,
                     default_name.toUtf8().constData());
        const QString filters = mime_filters(mime_types).join(QStringLiteral(";;"));
        QWidget *parent = g_ctx->scene;
        QStringList files;
        switch (mode) {
        case 0: {  // FileModeOpen
            const QString file = QFileDialog::getOpenFileName(
                parent, tr_key("qt.dialog.open", "Open"), QString(), filters);
            if (!file.isEmpty()) files << file;
            break;
        }
        case 1:  // FileModeOpenMultiple
            files = QFileDialog::getOpenFileNames(
                parent, tr_key("qt.dialog.open", "Open"), QString(), filters);
            break;
        case 2: {  // FileModeUploadFolder
            const QString dir = QFileDialog::getExistingDirectory(
                parent, tr_key("qt.dialog.chooseFolder", "Choose folder"));
            if (!dir.isEmpty()) files << dir;
            break;
        }
        case 3: {  // FileModeSave
            const QString file = QFileDialog::getSaveFileName(
                parent, tr_key("qt.dialog.save", "Save"), default_name, filters);
            if (!file.isEmpty()) {
                files << file;
                watch_app_write(file, QStringLiteral("picker"));
            }
            break;
        }
        default:
            break;
        }
        if (files.isEmpty()) {
            std::fprintf(stderr, "liteaura: file dialog cancelled\n");
        } else {
            for (const QString &file : files)
                std::fprintf(stderr, "liteaura: file dialog chose %s\n", file.toUtf8().constData());
        }
        request->setProperty("accepted", true);
        if (files.isEmpty()) QMetaObject::invokeMethod(request, "dialogReject");
        else QMetaObject::invokeMethod(request, "dialogAccept", Q_ARG(QVariant, QVariant(files)));
    }

    /// One diagnostic line from the web side, so the shell's log carries what a
    /// page did without going through the window's console.
    /// What the app view runs when the pointer goes onto a page (see
    /// `pointerOnPage` in the scene). Here and not in the QML: moc scans
    /// that raw string, and nested quotes derail it.
    Q_INVOKABLE QString pointerScript(double x, double y) const {
        return QStringLiteral("window.dispatchEvent(new CustomEvent('native:pointer',"
                              "{detail:{x:%1,y:%2}}))").arg(qRound(x)).arg(qRound(y));
    }
    Q_INVOKABLE void logNote(const QString &tag, const QString &detail) const {
        std::fprintf(stderr, "liteaura: %s %s\n", tag.toUtf8().constData(),
                     detail.toUtf8().constData());
    }

    /// A page-script result.
    ///
    /// The clipboard filter uses the token `copy` and reports the selection to
    /// the shared clipboard history; every other token is an AI-bridge request
    /// and travels back to the app as a `page-js` view event.
    Q_INVOKABLE void pageJsResult(const QString &id, const QString &token,
                                  const QString &text) {
        if (token == QLatin1String("copy")) {
            if (!g_clipboard_cb || text.isEmpty()) return;
            g_clipboard_cb(g_cb_userdata, "copy", text.toUtf8().constData());
            return;
        }
        const QJsonObject result{
            {QStringLiteral("token"), token},
            {QStringLiteral("result"), text},
        };
        emit_view(id, "page-js",
                  QString::fromUtf8(QJsonDocument(result).toJson(QJsonDocument::Compact)));
    }

    /// Results of `runJs`: id 1 is the benchmark, id 2 the watchdog's sign of
    /// life (watchdog.rs), negative ids are the debug hooks (eval, probe).
    Q_INVOKABLE void jsResult(int id, const QString &value) {
        if (id == -1) {  // LITEAURA_QT_EVAL
            std::printf("liteaura: eval %s\n", value.toUtf8().constData());
            std::fflush(stdout);
            if (const char *path = std::getenv("LITEAURA_QT_SCREENSHOT")) {
                const QImage image = g_ctx->scene->grabFramebuffer();
                image.save(QString::fromLocal8Bit(path), "PNG");
                std::printf("liteaura: screenshot -> %s\n", path);
                std::fflush(stdout);
            }
            if (g_eval_exit) QCoreApplication::quit();
            return;
        }
        if (id == -2) {  // probe
            std::printf("liteaura: loadFinished=true probe=%s\n", value.toUtf8().constData());
            std::fflush(stdout);
            if (const char *path = std::getenv("LITEAURA_QT_SCREENSHOT")) {
                const QImage image = g_ctx->scene->grabFramebuffer();
                image.save(QString::fromLocal8Bit(path), "PNG");
                std::printf("liteaura: screenshot -> %s\n", path);
                std::fflush(stdout);
            }
            QCoreApplication::quit();
            return;
        }
        if (!g_ctx || !g_ctx->js_cb) return;
        g_ctx->js_cb(g_ctx->userdata, id, value.toUtf8().constData());
    }

private:
    /// The probe the migration checks use: one script on the app view, then quit.
    void maybe_probe() {
        if (!g_ctx || !g_probe) return;
        g_probe = false;
        QTimer::singleShot(9000, g_ctx->scene_root, []() {
            const QString script = QStringLiteral(R"JS(
(() => {
  const out = {};
  try {
    out.optionalChaining = ({ a: { b: 1 } })?.a?.b === 1;
    out.nullish = (null ?? 'x') === 'x';
    out.ua = navigator.userAgent;
    out.secureContext = window.isSecureContext;
    out.devicePixelRatio = window.devicePixelRatio;
    out.hidden = document.hidden;
    out.title = document.title;
    out.readyState = document.readyState;
    out.ipc = typeof window.ipc;
    out.tiles = document.querySelectorAll('.tile').length;
    out.canvases = document.querySelectorAll('canvas').length;
    out.htmlLength = document.body ? document.body.innerHTML.length : 0;
  } catch (e) { out.syntax = String(e); }
  return JSON.stringify(out);
})()
)JS");
            QMetaObject::invokeMethod(g_ctx->scene_root, "runJs", Q_ARG(QVariant, script),
                                      Q_ARG(QVariant, -2));
        });
    }

    QUrl app_url_;
    QString storage_path_;
    QString cache_path_;
    QString user_agent_;
    QObject *app_bridge_ = nullptr;
    QObject *child_bridge_ = nullptr;
    QObject *mask_item_ = nullptr;
    QObject *app_channel_ = nullptr;
    QObject *stage_channel_ = nullptr;
    double page_zoom_ = 1.0;
};

void Shell::viewPrinted(const QString &id, const QString &path, bool ok) {
    g_printing.remove(id);
    QJsonObject result{
        {QStringLiteral("ok"), ok},
        {QStringLiteral("path"), path},
    };
    if (!ok) {
        // A failed print can leave an empty file behind.
        QFile::remove(path);
        result.insert(QStringLiteral("error"), QStringLiteral("printing failed"));
    }
    std::fprintf(stderr, "liteaura: print %s %s\n", ok ? "saved" : "failed",
                 path.toUtf8().constData());
    emit_view(id, "printed", QString::fromUtf8(QJsonDocument(result).toJson(QJsonDocument::Compact)));
}

Shell g_shell;

/// The top-level window, reporting moves (the benchmark's dragging signal).
class LiteAuraWindow : public QMainWindow {
protected:
    void moveEvent(QMoveEvent *event) override {
        const QPoint position = event->pos();
        emit_view(QStringLiteral("window"), "move",
                  QStringLiteral("%1,%2").arg(position.x()).arg(position.y()));
        QMainWindow::moveEvent(event);
    }
};

/// The page view owning the focused item, or an empty string.
QString focused_page_id() {
    if (!g_ctx) return QString();
    QQuickItem *item = nullptr;
    if (auto *window = qobject_cast<QQuickWindow *>(QGuiApplication::focusWindow())) {
        item = window->activeFocusItem();
    }
    if (!item) {
        if (auto *widget = qobject_cast<QQuickWidget *>(QGuiApplication::focusObject())) {
            item = widget->quickWindow() ? widget->quickWindow()->activeFocusItem() : nullptr;
        }
    }
    for (QQuickItem *walk = item; walk; walk = walk->parentItem()) {
        for (auto it = g_ctx->children.constBegin(); it != g_ctx->children.constEnd(); ++it) {
            if (static_cast<QObject *>(walk) == it.value()) return it.key();
        }
    }
    return QString();
}

/// The key name `src/keys.rs` uses for a Qt key, or empty for a modifier.
QString shortcut_key_name(int key) {
    if (key >= Qt::Key_A && key <= Qt::Key_Z) return QString(QChar(char16_t(u'a' + (key - Qt::Key_A))));
    if (key >= Qt::Key_0 && key <= Qt::Key_9) return QString(QChar(char16_t(u'0' + (key - Qt::Key_0))));
    if (key >= Qt::Key_F1 && key <= Qt::Key_F35) return QStringLiteral("f%1").arg(key - Qt::Key_F1 + 1);
    switch (key) {
    case Qt::Key_Plus: return QStringLiteral("plus");
    case Qt::Key_Equal: return QStringLiteral("equal");
    case Qt::Key_Minus:
    case Qt::Key_Underscore: return QStringLiteral("minus");
    case Qt::Key_Escape: return QStringLiteral("escape");
    // Alt+Print arrives as SysReq on X11.
    case Qt::Key_Print:
    case Qt::Key_SysReq: return QStringLiteral("print");
    case Qt::Key_Return:
    case Qt::Key_Enter: return QStringLiteral("enter");
    case Qt::Key_Tab:
    case Qt::Key_Backtab: return QStringLiteral("tab");
    case Qt::Key_Space: return QStringLiteral("space");
    case Qt::Key_Backspace: return QStringLiteral("backspace");
    case Qt::Key_Delete: return QStringLiteral("delete");
    case Qt::Key_Home: return QStringLiteral("home");
    case Qt::Key_End: return QStringLiteral("end");
    case Qt::Key_PageUp: return QStringLiteral("pageup");
    case Qt::Key_PageDown: return QStringLiteral("pagedown");
    case Qt::Key_Left: return QStringLiteral("left");
    case Qt::Key_Right: return QStringLiteral("right");
    case Qt::Key_Up: return QStringLiteral("up");
    case Qt::Key_Down: return QStringLiteral("down");
    case Qt::Key_Control:
    case Qt::Key_Shift:
    case Qt::Key_Alt:
    case Qt::Key_AltGr:
    case Qt::Key_Meta:
    case Qt::Key_Super_L:
    case Qt::Key_Super_R:
    case Qt::Key_unknown: return QString();
    default: return QKeySequence(key).toString(QKeySequence::PortableText).toLower();
    }
}

/// `ctrl+alt+shift+meta+key` for a key event, or empty for a bare modifier.
QString shortcut_keys(const QKeyEvent *event) {
    const QString name = shortcut_key_name(event->key());
    if (name.isEmpty()) return QString();
    const Qt::KeyboardModifiers mods = event->modifiers();
    QString keys;
    if (mods.testFlag(Qt::ControlModifier)) keys += QStringLiteral("ctrl+");
    if (mods.testFlag(Qt::AltModifier)) keys += QStringLiteral("alt+");
    if (mods.testFlag(Qt::ShiftModifier)) keys += QStringLiteral("shift+");
    if (mods.testFlag(Qt::MetaModifier)) keys += QStringLiteral("meta+");
    return keys + name;
}

/// The keys a focused Browser page must not eat.
///
/// A page is a separate web view: while it has the keyboard, the app's DOM
/// never sees a key, so Ctrl+F, Ctrl+P, the zoom keys or Print Screen would go
/// to the page (or nowhere). For the accelerators the app registered
/// (`liteaura_qt_set_shortcuts`, defaults in `src/keys.rs`) the filter
/// swallows the press, and its release, and reports it as a `shortcut` view
/// event; the web side runs the handler a keydown in its own document would.
/// Every other key reaches the page untouched.
class LiteAuraKeyFilter : public QObject {
public:
    using QObject::QObject;

protected:
    bool eventFilter(QObject *watched, QEvent *event) override {
        const QEvent::Type type = event->type();
        if (type != QEvent::KeyPress && type != QEvent::KeyRelease) {
            return QObject::eventFilter(watched, event);
        }
        auto *key = static_cast<QKeyEvent *>(event);
        if (type == QEvent::KeyRelease) {
            // The release of a press that was handed to the app: the page
            // never saw the press, so it must not see half a key either.
            if (swallowed_ != 0 && key->key() == swallowed_) {
                if (!key->isAutoRepeat()) swallowed_ = 0;
                return true;
            }
            return QObject::eventFilter(watched, event);
        }
        // Escape leaves a page's own fullscreen, as in Chrome: the engine does
        // not do it by itself, and the page (where the focus is) would only
        // see a key. Leaving comes back through onFullScreenRequested.
        if (key->key() == Qt::Key_Escape && key->modifiers() == Qt::NoModifier
            && !g_page_fullscreen.isEmpty() && g_ctx && g_ctx->scene_root) {
            QString id = focused_page_id();
            if (!g_page_fullscreen.contains(id)) id = *g_page_fullscreen.constBegin();
            swallowed_ = key->key();
            QMetaObject::invokeMethod(g_ctx->scene_root, "pageAction", Q_ARG(QVariant, id),
                                      Q_ARG(QVariant, QStringLiteral("ExitFullScreen")));
            return true;
        }
        if (g_shortcuts.isEmpty()) return QObject::eventFilter(watched, event);
        const QString keys = shortcut_keys(key);
        if (keys.isEmpty()) return QObject::eventFilter(watched, event);
        const auto found = g_shortcuts.constFind(keys);
        if (found == g_shortcuts.constEnd()) return QObject::eventFilter(watched, event);
        const QString id = focused_page_id();
        if (id.isEmpty()) return QObject::eventFilter(watched, event);
        if (found->finding_only && !g_finding.contains(id)) {
            return QObject::eventFilter(watched, event);
        }
        swallowed_ = key->key();
        const QJsonObject payload{
            {QStringLiteral("action"), found->action},
            {QStringLiteral("keys"), keys},
            {QStringLiteral("repeat"), key->isAutoRepeat()},
        };
        emit_view(id, "shortcut",
                  QString::fromUtf8(QJsonDocument(payload).toJson(QJsonDocument::Compact)));
        return true;
    }

private:
    int swallowed_ = 0;
};

/// Ctrl/Cmd+C pressed inside a Browser-plugin page.
///
/// The page is a separate web view, so the app's DOM never sees this key and
/// nothing would record the copy for the clipboard history. The filter runs the
/// engine's own Copy action -- so a site's copy handler still wins -- reports
/// the selection to Rust (which forwards it to the app's clipboard service) and
/// swallows the key so the engine does not copy a second time.
class LiteAuraClipboardFilter : public QObject {
public:
    using QObject::QObject;

protected:
    bool eventFilter(QObject *watched, QEvent *event) override {
        if (event->type() != QEvent::KeyPress) return QObject::eventFilter(watched, event);
        auto *key = static_cast<QKeyEvent *>(event);
        const Qt::KeyboardModifiers mods = key->modifiers();
        if (!mods.testFlag(Qt::ControlModifier) && !mods.testFlag(Qt::MetaModifier)) {
            return QObject::eventFilter(watched, event);
        }
        // Shift keeps its engine meanings (Ctrl+Shift+C is the inspector), and
        // Alt-combos are the app's own shortcuts.
        if (mods.testFlag(Qt::ShiftModifier) || mods.testFlag(Qt::AltModifier)) {
            return QObject::eventFilter(watched, event);
        }
        if (key->key() != Qt::Key_C) return QObject::eventFilter(watched, event);

        const QString id = focused_page_id();
        if (id.isEmpty()) return QObject::eventFilter(watched, event);

        // Run the engine's Copy, then report whatever was selected (empty means
        // it was not a copy at all).
        QMetaObject::invokeMethod(g_ctx->scene_root, "pageAction", Q_ARG(QVariant, id),
                                  Q_ARG(QVariant, QStringLiteral("Copy")));
        QMetaObject::invokeMethod(g_ctx->scene_root, "pageJs", Q_ARG(QVariant, id),
                                  Q_ARG(QVariant, QStringLiteral("copy")),
                                  Q_ARG(QVariant, QStringLiteral("window.getSelection().toString()")));
        return true;  // handled: the engine must not process the key again
    }
};

}  // namespace

IpcBridge::IpcBridge(liteaura_ipc_cb callback, void *userdata, bool privileged, QObject *parent)
    : QObject(parent), callback_(callback), userdata_(userdata), privileged_(privileged) {}

namespace {
/// Call one of the scene's stage functions (see the stage view in kSceneQml).
void stage_call(const char *method) {
    if (g_ctx && g_ctx->scene_root) QMetaObject::invokeMethod(g_ctx->scene_root, method);
}
}  // namespace

/// Give the keyboard back to the app view. A page view that had the focus and
/// is hidden (the lock screen covering a Browser page) loses it, and Qt Quick
/// hands it to nobody: the lock screen then saw the mouse but no key, so the
/// password could not be typed.
static void focus_app_view() {
    if (!g_ctx) return;
    if (auto *app = qobject_cast<QQuickItem *>(g_ctx->app_view)) app->forceActiveFocus();
}

void IpcBridge::postMessage(const QString &body) {
    // The stage view (an update prepared behind the lock screen) says one
    // thing only: that its lock screen is painted. Nothing else it posts
    // reaches the shell, it is a stand-in and drives nothing.
    if (stage_) {
        if (body == QLatin1String("liteaura:stage:ready")) stage_call("stageReady");
        return;
    }
    // A non-privileged view (a browsing page) may only ask to leave the kiosk,
    // and only as the Alt+Q / Cmd+Q shortcut does: with the modifier actually
    // held on the keyboard. The page's own script shares this bridge, so
    // without that check any site (or ad) could end the user's session by
    // posting the message itself; it cannot fake the keyboard's state.
    if (!privileged_) {
        if (body != QLatin1String("liteaura:exit")) {
            return;
        }
        const Qt::KeyboardModifiers held = QGuiApplication::queryKeyboardModifiers();
        if (!held.testFlag(Qt::AltModifier) && !held.testFlag(Qt::MetaModifier)) {
            return;
        }
    } else {
        // Defense in depth over the navigation handler: the privileged bridge
        // only forwards while the document is still on the app origin.
        if (!g_ctx || !g_ctx->app_view ||
            !is_app_origin(g_ctx->app_view->property("url").toUrl())) {
            return;
        }
    }
    if (privileged_) {
        if (body == QLatin1String("liteaura:stage")) {
            stage_call("stageBegin");
            return;
        }
        if (body == QLatin1String("liteaura:stage:ready")) {
            stage_call("stageAppReady");
            return;
        }
        // Unlocked while the stage was still loading: nothing to hide behind.
        if (body == QLatin1String("liteaura:unlocked")) stage_call("stageAbort");
        // The lock screen lives in the app view: its keys must land there,
        // wherever the focus was when it came up.
        if (body == QLatin1String("liteaura:locked")) focus_app_view();
    }
    if (callback_) callback_(userdata_, body.toUtf8().constData());
}

// ── The Touch Bar surface ────────────────────────────────────────────────

namespace {

/// How the surface is sampled. Grabbing is the only way to get the page's
/// pixels out of the scene, so it is done only while there is something to
/// see: at frame rate for a short burst after anything that can change the
/// picture (a touch, a script, a title change from the page; the page keeps
/// bumping its title while it animates), and at a slower rate for as long as
/// consecutive frames keep differing.
/// Otherwise a slow tick re-sends the picture, so a panel that only became
/// ours later (tiny-dfr stopped) still gets it.
struct Bar {
    QQuickItem *view = nullptr;
    QTimer *timer = nullptr;
    QSharedPointer<QQuickItemGrabResult> pending;
    QImage last;
    liteaura_bar_frame_cb cb = nullptr;
    void *userdata = nullptr;
    QSize size;
    QUrl url;
    QElapsedTimer clock;
    qint64 burst_until = 0;
    qint64 ambient_until = 0;
    QString dump;
};
Bar *g_bar = nullptr;

const int kBarFrameMs = 16;
const int kBarAmbientMs = 66;
const int kBarIdleMs = 2000;
const int kBarBurstMs = 700;

void bar_tick() {
    Bar *bar = g_bar;
    if (!bar || !bar->view || bar->pending) return;
    // Three rates: frame rate right after something asked for it, a slower
    // one while the picture merely keeps moving on its own (the assistant's
    // dots shimmer a dozen times a second at rest), and the idle tick.
    const qint64 now = bar->clock.elapsed();
    const bool bursting = now < bar->burst_until;
    const int wanted = bursting ? kBarFrameMs : now < bar->ambient_until ? kBarAmbientMs : kBarIdleMs;
    if (bar->timer->interval() != wanted) bar->timer->setInterval(wanted);
    auto grab = bar->view->grabToImage(bar->size);
    if (!grab) return;
    bar->pending = grab;
    // The slot must not hold the grab strongly: the connection lives on the
    // grab result itself, so a captured QSharedPointer keeps every result (and
    // its image) alive forever — at the ambient rate that leaked ~13 MB/s until
    // the kernel killed the shell. `pending` is the only owner; it is handed to
    // a queued call so the result is freed after its own signal has returned.
    QQuickItemGrabResult *result = grab.data();
    QObject::connect(result, &QQuickItemGrabResult::ready, bar->timer, [result, bursting]() {
        Bar *bar = g_bar;
        if (!bar) return;
        QSharedPointer<QQuickItemGrabResult> done = std::move(bar->pending);
        bar->pending.reset();
        QImage image = result->image().convertToFormat(QImage::Format_RGB32);
        QMetaObject::invokeMethod(qApp, [done]() {}, Qt::QueuedConnection);
        if (image.isNull()) return;
        const bool changed = image != bar->last;
        if (changed) {
            bar->last = image;
            // Still moving: keep sampling, at the slower rate unless the
            // page or a touch asks for more.
            bar->ambient_until = bar->clock.elapsed() + kBarBurstMs;
            if (!bar->dump.isEmpty()) image.save(bar->dump);
        }
        if ((changed || !bursting) && bar->cb) {
            bar->cb(bar->userdata, bar->last.constBits(), bar->last.width(), bar->last.height(),
                    int(bar->last.bytesPerLine()));
        }
    });
}

void bar_wake(int burst_ms) {
    Bar *bar = g_bar;
    if (!bar || !bar->timer) return;
    bar->burst_until = qMax(bar->burst_until, bar->clock.elapsed() + burst_ms);
    if (bar->timer->interval() != kBarFrameMs) bar->timer->start(kBarFrameMs);
}

/// The page bumps its title whenever its picture changes for a reason the
/// shell cannot see (new state from the app, a clock tick).
void bar_title_changed(const QString &) { bar_wake(kBarBurstMs); }

/// A dead renderer leaves a frozen bar; load the page again after a moment.
void bar_crashed() {
    QTimer::singleShot(2000, qApp, []() {
        if (g_bar && g_bar->view) g_bar->view->setProperty("url", g_bar->url);
    });
}

}  // namespace

extern "C" {

int liteaura_qt_bar_create(const char *url, int width, int height, liteaura_bar_frame_cb cb,
                           void *userdata) {
    if (!g_ctx || !g_ctx->scene_root || !g_ctx->profile || g_bar) return 0;
    auto *component = new QQmlComponent(g_ctx->scene->engine(), g_ctx->scene);
    component->setData(QByteArray(kBarQml), QUrl(QStringLiteral("qrc:/liteaura/bar.qml")));
    if (component->isError()) {
        for (const QQmlError &error : component->errors())
            std::fprintf(stderr, "liteaura: bar: %s\n", error.toString().toUtf8().constData());
        return 0;
    }
    QVariantMap initial;
    initial.insert(QStringLiteral("profile"), QVariant::fromValue<QObject *>(g_ctx->profile));
    auto *view = qobject_cast<QQuickItem *>(
        component->createWithInitialProperties(initial, qmlContext(g_ctx->scene_root)));
    if (!view) {
        std::fprintf(stderr, "liteaura: could not create the Touch Bar view\n");
        return 0;
    }
    view->setParentItem(g_ctx->scene_root);
    // Left of the window: in the scene (so the engine keeps rendering it) but
    // never on the screen.
    view->setX(-(width + 64));
    view->setY(0);
    view->setWidth(width);
    view->setHeight(height);

    auto *bar = new Bar;
    bar->view = view;
    bar->cb = cb;
    bar->userdata = userdata;
    bar->size = QSize(width, height);
    bar->url = QUrl(QString::fromUtf8(url));
    if (const char *dump = std::getenv("LITEAURA_TOUCHBAR_DUMP")) bar->dump = QString::fromLocal8Bit(dump);
    bar->clock.start();
    bar->timer = new QTimer(qApp);
    QObject::connect(bar->timer, &QTimer::timeout, qApp, []() { bar_tick(); });
    g_bar = bar;
    bar->timer->start(kBarIdleMs);
    view->setProperty("url", bar->url);
    bar_wake(3000);
    return 1;
}

void liteaura_qt_bar_run_js(const char *script) {
    if (!g_bar || !g_bar->view) return;
    QMetaObject::invokeMethod(g_bar->view, "evaluate",
                              Q_ARG(QVariant, QString::fromUtf8(script)));
    bar_wake(kBarBurstMs);
}

void liteaura_qt_bar_reload(void) {
    if (g_bar && g_bar->view) g_bar->view->setProperty("url", g_bar->url);
}

void liteaura_qt_send_function_key(int number) {
    if (!g_ctx || !g_ctx->scene || number < 1 || number > 12) return;
    // The X11 keycode and keysym go along, so the page sees a complete event
    // (`code` comes from the scan code).
    const quint32 scan = number <= 10 ? 66 + number : 84 + number;
    const quint32 keysym = 0xffbe + (number - 1);
    const int key = Qt::Key_F1 + (number - 1);
    for (QEvent::Type type : {QEvent::KeyPress, QEvent::KeyRelease}) {
        QCoreApplication::postEvent(
            g_ctx->scene, new QKeyEvent(type, key, Qt::NoModifier, scan, keysym, 0));
    }
}

}  // extern "C"

void liteaura_qt_inject_script(const char *name, const char *source) {
    g_pending_scripts.append(InjectedScript{QString::fromUtf8(name), QString::fromUtf8(source)});
}

/// Include (or leave out) the ad-filter scriptlets and re-apply every live
/// view's collection. A collection is only read when a document is created, so
/// this takes effect on the next navigation of an already-open tab — and right
/// away for a tab opened afterwards.
void liteaura_qt_set_filter_scripts(int on) {
    g_filter_scripts = on != 0;
    if (!g_ctx || !g_ctx->scene_root) return;  // before the scene: recorded only
    if (g_ctx->app_view) {
        QMetaObject::invokeMethod(g_ctx->scene_root, "applyScripts",
                                  Q_ARG(QVariant, QVariant::fromValue(g_ctx->app_view)));
    }
    for (QObject *view : g_ctx->children) {
        QMetaObject::invokeMethod(g_ctx->scene_root, "applyScripts",
                                  Q_ARG(QVariant, QVariant::fromValue(view)));
    }
}

void liteaura_qt_set_window(const char *title, int width, int height) {
    g_window_title = QString::fromUtf8(title);
    if (width > 0) g_window_width = width;
    if (height > 0) g_window_height = height;
}

void liteaura_qt_set_fullscreen(int fullscreen) {
    g_window_fullscreen = fullscreen;
}

void liteaura_qt_set_strings(const char *strings_json) {
    const QJsonDocument doc = QJsonDocument::fromJson(QByteArray(strings_json));
    if (!doc.isObject()) return;
    const QJsonObject obj = doc.object();
    for (auto it = obj.begin(); it != obj.end(); ++it) {
        if (it.value().isString()) g_strings.insert(it.key(), it.value().toString());
    }
}

static QString color_scheme_file() {
    return g_data_dir.isEmpty() ? QString() : g_data_dir + QStringLiteral("/color-scheme");
}

/// Keep the app's scheme for the next start. Written only when it changes.
static void save_page_color_scheme(bool dark) {
    const QString path = color_scheme_file();
    if (path.isEmpty()) return;
    const QByteArray value = dark ? QByteArrayLiteral("dark") : QByteArrayLiteral("light");
    QFile file(path);
    if (file.open(QIODevice::ReadOnly) && file.readAll().trimmed() == value) return;
    file.close();
    QDir().mkpath(g_data_dir);
    if (file.open(QIODevice::WriteOnly | QIODevice::Truncate)) file.write(value + '\n');
}

/// Hand Blink the saved scheme as `preferredColorScheme` (0 dark, 1 light), so
/// every page reports it through `prefers-color-scheme`. Must run before
/// QtWebEngine initialises: Chromium reads its switches once. No saved scheme
/// means light, the app's default theme (dusk).
static void apply_page_color_scheme() {
    QFile file(color_scheme_file());
    const bool dark = file.open(QIODevice::ReadOnly) && file.readAll().trimmed() == "dark";
    QByteArray flags = qgetenv("QTWEBENGINE_CHROMIUM_FLAGS");
    const QByteArray setting =
        QByteArrayLiteral("preferredColorScheme=") + (dark ? "0" : "1");
    static const QRegularExpression existing(QStringLiteral("--blink-settings=(\\S+)"));
    const QRegularExpressionMatch match = existing.match(QString::fromUtf8(flags));
    if (match.hasMatch()) {
        // Merge into a --blink-settings already given, so neither is lost.
        flags.replace(match.captured(0).toUtf8(),
                      match.captured(0).toUtf8() + ',' + setting);
    } else {
        if (!flags.isEmpty()) flags += ' ';
        flags += QByteArrayLiteral("--blink-settings=") + setting;
    }
    qputenv("QTWEBENGINE_CHROMIUM_FLAGS", flags);
}

int liteaura_qt_run(const char *url, const char *data_dir, int probe, liteaura_ipc_cb ipc,
                 liteaura_view_cb view_cb, liteaura_pump_cb pump, liteaura_js_cb js, void *userdata) {
    // QtWebEngine wants a shared OpenGL context group; set before QApplication.
    QCoreApplication::setAttribute(Qt::AA_ShareOpenGLContexts);
    g_data_dir = QString::fromLocal8Bit(data_dir);
    apply_page_color_scheme();
    QtWebEngineQuick::initialize();

    int argc = 1;
    char name[] = "liteaura";
    char *argv[] = {name, nullptr};
    QApplication app(argc, argv);
    // A child's account: family DNS over HTTPS, no fallback to the system's,
    // before any profile exists.
    if (!g_family_doh.isEmpty()) {
        QWebEngineGlobalSettings::DnsMode mode;
        mode.secureMode = QWebEngineGlobalSettings::SecureDnsMode::SecureOnly;
        mode.serverTemplates = QStringList{g_family_doh};
        if (!QWebEngineGlobalSettings::setDnsMode(mode)) {
            qWarning("liteaura: family DNS over HTTPS could not be set");
        }
    }
    QApplication::setApplicationName("liteaura");
    QApplication::setOrganizationName("shiny");

    Context context;
    context.ipc_cb = ipc;
    context.view_cb = view_cb;
    context.pump_cb = pump;
    context.js_cb = js;
    context.userdata = userdata;
    context.bootstrap = bootstrap_script(load_qwebchannel_js());
    g_ctx = &context;
    g_probe = probe != 0;
    // Ctrl/Cmd+C inside a Browser page is invisible to the app; this app-wide
    // filter reports it into the clipboard history.
    app.installEventFilter(new LiteAuraClipboardFilter(&app));
    // Find, zoom, print and Print Screen keys pressed inside a Browser page go
    // to the app as `shortcut` view events instead of to the page.
    app.installEventFilter(new LiteAuraKeyFilter(&app));
    // The start URL *is* the app origin for this run; child views may browse
    // anywhere, the main view may not. The app view itself is not pointed at it
    // yet: `Shell.setProfiles` does that once the profile is configured, so no
    // load can race the storage/cookie setup.
    g_app_origin = QUrl(QString::fromLocal8Bit(url));

    // Storage paths and the cache live under the shell's data dir; the scene
    // binds them onto its profiles, which are created (and configured) before
    // anything loads. The UA is normalised here for the same reason: present as
    // plain Chromium, since the QtWebEngine token is an unusual fingerprint and
    // the app never parses it.
    const QString root = QString::fromLocal8Bit(data_dir);
    g_shell.set_storage(root + QStringLiteral("/storage"), root + QStringLiteral("/cache"));
    QString user_agent = QWebEngineProfile::defaultProfile()->httpUserAgent();
    user_agent.remove(QRegularExpression(QStringLiteral("QtWebEngine/[0-9.]+\\s*")));
    g_shell.set_user_agent(user_agent);

    // The IPC bridges: the app view is privileged (it drives the shell), every
    // page view shares one that may only ask to leave the kiosk.
    auto *app_bridge = new IpcBridge(ipc, userdata, /*privileged=*/true, &app);
    auto *child_bridge = new IpcBridge(ipc, userdata, /*privileged=*/false, &app);
    g_shell.set_bridges(app_bridge, child_bridge);
    auto *app_channel = new QQmlWebChannel(&app);
    app_channel->registerObject(QStringLiteral("ipc"), app_bridge);
    g_shell.set_app_channel(app_channel);
    auto *stage_bridge = new IpcBridge(ipc, userdata, /*privileged=*/false, &app);
    stage_bridge->set_stage(true);
    auto *stage_channel = new QQmlWebChannel(&app);
    stage_channel->registerObject(QStringLiteral("ipc"), stage_bridge);
    g_shell.set_stage_channel(stage_channel);
    g_masks = new MaskProvider;

    LiteAuraWindow window;
    window.setWindowTitle(g_window_title);
    auto *scene = new QQuickWidget(&window);
    scene->setResizeMode(QQuickWidget::SizeRootObjectToView);
    // Frames before the QML scene (and the WebEngineView) are up must be the
    // app's base canvas, never the default white.
    scene->setClearColor(QColor(0x07, 0x08, 0x0a));
    scene->engine()->addImageProvider(QStringLiteral("liteauramask"), g_masks);
    install_tooltip_delegate(scene->engine());
    scene->rootContext()->setContextProperty(QStringLiteral("shell"), &g_shell);
    scene->engine()->setObjectOwnership(&g_shell, QQmlEngine::CppOwnership);

    // Build the scene from the embedded QML so no qrc/rcc step is needed.
    auto *component = new QQmlComponent(scene->engine(), scene);
    component->setData(QByteArray(kSceneQml), QUrl(QStringLiteral("qrc:/liteaura/scene.qml")));
    if (component->isError()) {
        for (const QQmlError &error : component->errors())
            std::fprintf(stderr, "liteaura: scene: %s\n", error.toString().toUtf8().constData());
        return 1;
    }
    QObject *root_object = component->create(scene->rootContext());
    if (!root_object) {
        std::fprintf(stderr, "liteaura: could not create the scene\n");
        return 1;
    }
    scene->setContent(QUrl(), component, root_object);
    context.scene = scene;
    context.scene_root = qobject_cast<QQuickItem *>(root_object);
    window.setCentralWidget(scene);
    window.resize(g_window_width, g_window_height);

    // Show once the scene is up, and report the profile's final storage state
    // (read back, not echoed: Qt silently refuses some of these paths depending
    // on the order they were set in).
    QTimer::singleShot(0, &app, [&window]() {
        if (g_window_fullscreen) {
            window.showFullScreen();
        } else {
            window.show();
        }
        if (g_ctx && g_ctx->profile) {
            std::printf("liteaura: profile off-the-record %d\n", g_ctx->profile->isOffTheRecord());
            std::printf("liteaura: profile storage %s\n",
                        g_ctx->profile->persistentStoragePath().toUtf8().constData());
            std::printf("liteaura: profile cache   %s\n",
                        g_ctx->profile->cachePath().toUtf8().constData());
        }
    });

    // The shell's pump: queues are drained on this 100 ms tick (16 ms while
    // a trackpad gesture is live, see `liteaura_qt_pump_rate`).
    auto *timer = new QTimer(&app);
    QObject::connect(timer, &QTimer::timeout, &app, [&context]() {
        if (context.pump_cb) context.pump_cb(context.userdata);
    });
    timer->start(100);
    g_pump_timer.store(timer);

    // Debug hook: run one script on the app view after the page has settled.
    // Used by the migration checks; useful on the kiosk when something needs
    // inspecting. The script reports through `jsResult` (id -1).
    if (const char *eval_env = std::getenv("LITEAURA_QT_EVAL")) {
        const QString script = QString::fromUtf8(eval_env);
        const int delay_ms = [] {
            const char *value = std::getenv("LITEAURA_QT_EVAL_DELAY_MS");
            return value ? std::atoi(value) : 6000;
        }();
        g_eval_exit = std::getenv("LITEAURA_QT_EVAL_EXIT") != nullptr;
        QTimer::singleShot(delay_ms, &app, [script]() {
            QMetaObject::invokeMethod(g_ctx->scene_root, "runJs", Q_ARG(QVariant, script),
                                      Q_ARG(QVariant, -1));
        });
    }

    std::printf("liteaura: Qt %s (Quick scene)\n", qVersion());
    std::fflush(stdout);
    const int rc = app.exec();
    g_pump_timer.store(nullptr);
    return rc;
}

void liteaura_qt_quit(void) { QCoreApplication::quit(); }

void liteaura_qt_main_load(const char *url) {
    if (g_ctx && g_ctx->app_view) g_ctx->app_view->setProperty("url", QUrl(QString::fromUtf8(url)));
}

void liteaura_qt_main_zoom(double factor) {
    if (g_ctx && g_ctx->app_view) g_ctx->app_view->setProperty("zoomFactor", factor);
    g_shell.set_page_zoom(factor);
}

void liteaura_qt_main_run_js(const char *script, int callback_id) {
    if (!g_ctx || !g_ctx->scene_root) return;
    QMetaObject::invokeMethod(g_ctx->scene_root, "runJs",
                              Q_ARG(QVariant, QString::fromUtf8(script)),
                              Q_ARG(QVariant, callback_id));
}

long long liteaura_qt_main_renderer_pid(void) {
    if (!g_ctx || !g_ctx->app_view) return 0;
    return g_ctx->app_view->property("renderProcessPid").toLongLong();
}

void liteaura_qt_pump_rate(int interval_ms, int wake) {
    QTimer *timer = g_pump_timer.load();
    if (!timer) return;
    // Queued onto the timer's (GUI) thread: QTimer is not thread-safe, and the
    // pump callback must run where the webview lives.
    QMetaObject::invokeMethod(
        timer,
        [timer, interval_ms, wake]() {
            if (interval_ms > 0 && timer->interval() != interval_ms) timer->setInterval(interval_ms);
            if (wake && g_ctx && g_ctx->pump_cb) g_ctx->pump_cb(g_ctx->userdata);
        },
        Qt::QueuedConnection);
}

double liteaura_qt_screen_dpi(void) {
    QScreen *screen = QApplication::primaryScreen();
    return screen ? screen->physicalDotsPerInch() : 0.0;
}

void liteaura_qt_screen_size(int *width, int *height) {
    QScreen *screen = QApplication::primaryScreen();
    const QSize size = screen ? screen->geometry().size() : QSize();
    if (width) *width = size.width();
    if (height) *height = size.height();
}

void liteaura_qt_view_create(const char *id, const char *url, int x, int y, int w, int h,
                          int visible, int incognito) {
    if (!g_ctx || !g_ctx->scene_root) return;

    static QQmlComponent *page_component = nullptr;
    if (!page_component) {
        page_component = new QQmlComponent(g_ctx->scene->engine(), g_ctx->scene);
        page_component->setData(QByteArray(kPageQml), QUrl(QStringLiteral("qrc:/liteaura/page.qml")));
        if (page_component->isError()) {
            for (const QQmlError &error : page_component->errors())
                std::fprintf(stderr, "liteaura: page: %s\n", error.toString().toUtf8().constData());
            return;
        }
    }

    const QString key = QString::fromUtf8(id);
    QQuickWebEngineProfile *profile =
        (incognito && g_ctx->otr_profile) ? g_ctx->otr_profile : g_ctx->profile;
    QVariantMap initial;
    initial.insert(QStringLiteral("pageId"), key);
    initial.insert(QStringLiteral("sceneRoot"), QVariant::fromValue<QObject *>(g_ctx->scene_root));
    initial.insert(QStringLiteral("profile"), QVariant::fromValue<QObject *>(profile));
    QObject *object =
        page_component->createWithInitialProperties(initial, qmlContext(g_ctx->scene_root));
    auto *view = qobject_cast<QQuickItem *>(object);
    if (!view) {
        std::fprintf(stderr, "liteaura: could not create page view %s\n", id);
        return;
    }
    QQuickItem *layer =
        g_ctx->scene_root->findChild<QQuickItem *>(QStringLiteral("pagesLayer"));
    view->setParentItem(layer ? layer : g_ctx->scene_root);
    view->setX(x);
    view->setY(y);
    view->setWidth(w);
    view->setHeight(h);
    view->setVisible(visible != 0);
    // A cursor of the page's own, under the one the engine sets on its child
    // item. Without it, a page that has not set one yet (just shown again
    // after its window was dragged) let the cursor search fall through to the
    // app view, so the title bar's hand stayed over the page.
    view->setCursor(QCursor(Qt::ArrowCursor));
    g_ctx->children.insert(key, view);

    if (QObject *child_bridge = g_shell.childBridge()) {
        auto *channel = new QQmlWebChannel(view);
        channel->registerObject(QStringLiteral("ipc"), child_bridge);
        view->setProperty("webChannel", QVariant::fromValue<QObject *>(channel));
    }

    // Scripts must exist before the first load: the app's modules read
    // `window.ipc` during import.
    QMetaObject::invokeMethod(g_ctx->scene_root, "applyScripts",
                              Q_ARG(QVariant, QVariant::fromValue(view)));
    view->setProperty("url", QUrl(QString::fromUtf8(url)));
}

void liteaura_qt_view_navigate(const char *id, const char *url) {
    if (!g_ctx) return;
    if (QObject *view = g_ctx->children.value(QString::fromUtf8(id)))
        view->setProperty("url", QUrl(QString::fromUtf8(url)));
}

void liteaura_qt_view_bounds(const char *id, int x, int y, int w, int h) {
    if (!g_ctx) return;
    if (auto *view = qobject_cast<QQuickItem *>(g_ctx->children.value(QString::fromUtf8(id)))) {
        view->setX(x);
        view->setY(y);
        view->setWidth(w);
        view->setHeight(h);
    }
}

void liteaura_qt_view_visible(const char *id, int visible) {
    if (!g_ctx) return;
    if (auto *view = qobject_cast<QQuickItem *>(g_ctx->children.value(QString::fromUtf8(id)))) {
        // Visibility only. Whether hiding also freezes the page is the
        // engine's call, not the shell's: the lifecycleState binding in
        // kPageQml keeps a page the engine still needs running (audio, video,
        // a busy page) and freezes the rest, so a background tab keeps
        // playing instead of going silent. Writing lifecycleState here would
        // fight that binding.
        QQuickItem *focused = view->window() ? view->window()->activeFocusItem() : nullptr;
        const bool hadFocus = !visible && focused
                && (focused == view || view->isAncestorOf(focused));
        view->setVisible(visible != 0);
        if (hadFocus) focus_app_view();
    }
}

/// A page's input region: every point outside the holes. Set as the page
/// item's `containmentMask` (with clipping on, so Qt Quick also skips the
/// page's children there), a press or hover inside a hole falls through to
/// the app view below while the rest of the page keeps taking input.
class PageInputMask : public QObject {
    Q_OBJECT
public:
    using QObject::QObject;
    QList<QRectF> holes;
    Q_INVOKABLE bool contains(const QPointF &point) const {
        for (const QRectF &hole : holes)
            if (hole.contains(point)) return false;
        return true;
    }
};

// Cut a page where the app draws over it: `holes` are the CSS rects of open
// menus, the window's own popovers and any higher floating window, already
// scaled to native pixels. The item's own origin is subtracted here.
//
// The hole list is also the page's input region. A hole marked `edge` (the
// thin strip a hidden bar comes back from) only cuts its own rect out of the
// input: the page keeps taking clicks everywhere else, so a fullscreen video's
// controls still work while the pointer can reach the app at the screen edge.
// Any other hole (a menu, a popover) disables the whole page, so a press inside
// it reaches the app view below (a disabled item is skipped by Qt Quick's
// delivery) and keyboard focus leaves the page, while the page keeps rendering.
void liteaura_qt_view_mask(const char *id, const char *holes_json) {
    if (!g_ctx) return;
    const QString key = QString::fromUtf8(id);
    auto *view = qobject_cast<QQuickItem *>(g_ctx->children.value(key));
    if (!view) return;

    const QJsonDocument doc =
        QJsonDocument::fromJson(QByteArray(holes_json ? holes_json : ""));
    const QJsonArray holes = doc.array();
    QList<QRectF> rects;
    bool onlyEdges = true;
    for (const QJsonValue &value : holes) {
        const QJsonObject hole = value.toObject();
        if (!hole.value(QStringLiteral("edge")).toBool()) onlyEdges = false;
        const double dpr = hole.value(QStringLiteral("dpr")).toDouble(1.0);
        rects.append(QRectF(hole.value(QStringLiteral("x")).toDouble() * dpr - view->x(),
                            hole.value(QStringLiteral("y")).toDouble() * dpr - view->y(),
                            hole.value(QStringLiteral("w")).toDouble() * dpr,
                            hole.value(QStringLiteral("h")).toDouble() * dpr));
    }

    view->setEnabled(onlyEdges);
    auto *mask = view->findChild<PageInputMask *>(QString(), Qt::FindDirectChildrenOnly);
    if (rects.isEmpty()) {
        if (mask) {
            view->setContainmentMask(nullptr);
            view->setClip(false);
            delete mask;
        }
    } else {
        if (!mask) mask = new PageInputMask(view);
        mask->holes = rects;
        view->setClip(true);
        view->setContainmentMask(mask);
    }

    const bool cut = !rects.isEmpty();
    if (QObject *layer = view->property("layer").value<QObject *>())
        layer->setProperty("enabled", cut);
    if (g_ctx->mask_image) {
        // The mask is made smaller than the page (see MaskProvider): the
        // item is sized to the page so the effect stretches it over the page.
        g_ctx->mask_image->setProperty("width", view->width());
        g_ctx->mask_image->setProperty("height", view->height());
        g_ctx->mask_image->setProperty(
            "source", cut ? g_masks->add(rects, qRound(view->width()), qRound(view->height()))
                          : QString());
    }
}

// A picture of a page for the app to draw under it (see liteaura.h). The grab
// takes the item's own content, so the holes cut by its layer effect are not
// in it. Encoding a full-screen page takes tens of milliseconds: it runs on a
// pool thread, and the answer is queued back to the GUI thread.
// The last picture of each page the app holds, so the next one can send only
// what changed. Main thread only.
struct SnapBase {
    QImage image;
    quint64 version = 0;
};
static QHash<QString, SnapBase> g_snap_base;
static quint64 g_snap_version = 0;

// A picture is compared in squares of this many pixels (a multiple of JPEG's
// 8 px blocks, so a square's edges line up with its blocks).
static constexpr int kSnapTile = 128;
// Past this share of changed squares, one whole picture is smaller and faster
// to draw than many squares.
static constexpr double kSnapFullShare = 0.5;

static QString snap_jpeg(const QImage &image) {
    QByteArray bytes;
    QBuffer buffer(&bytes);
    buffer.open(QIODevice::WriteOnly);
    if (!image.save(&buffer, "JPEG", 88)) return QString();
    return QStringLiteral("data:image/jpeg;base64,") + QString::fromLatin1(bytes.toBase64());
}

void liteaura_qt_view_snapshot(const char *id, const char *token, int full, int half) {
    if (!g_ctx || !id) return;
    const QString key = QString::fromUtf8(id);
    const QString tok = QString::fromUtf8(token ? token : "");
    auto fail = [key, tok]() {
        const QJsonObject result{{QStringLiteral("token"), tok}, {QStringLiteral("ok"), false}};
        emit_view(key, "snapshot",
                  QString::fromUtf8(QJsonDocument(result).toJson(QJsonDocument::Compact)));
    };
    auto *view = qobject_cast<QQuickItem *>(g_ctx->children.value(key));
    if (!view || !view->isVisible() || view->width() < 1 || view->height() < 1) {
        fail();
        return;
    }
    // The window's native size, or half of it (read back is the costly part).
    const qreal dpr = view->window() ? view->window()->effectiveDevicePixelRatio() : 1.0;
    const QSize native = (view->size() * dpr).toSize();
    const QSize size = half ? QSize(qMax(1, native.width() / 2), qMax(1, native.height() / 2)) : native;
    QSharedPointer<QQuickItemGrabResult> grab = view->grabToImage(size);
    if (!grab) {
        fail();
        return;
    }
    // The base the window holds: none when it asks for the whole picture.
    if (full) g_snap_base.remove(key);
    const SnapBase base = g_snap_base.value(key);
    // The result must outlive this call, but the slot must not own it (the
    // connection lives on the result: see `bar_tick`). A heap holder does,
    // freed by a queued call once the signal has returned.
    auto *holder = new QSharedPointer<QQuickItemGrabResult>(grab);
    QObject::connect(grab.data(), &QQuickItemGrabResult::ready, qApp, [holder, key, tok, base, fail]() {
        const QImage grabbed = (*holder)->image();
        QMetaObject::invokeMethod(qApp, [holder]() { delete holder; }, Qt::QueuedConnection);
        if (grabbed.isNull()) {
            fail();
            return;
        }
        // Everything heavy (the comparison and the JPEGs) runs off the UI thread.
        QThreadPool::globalInstance()->start([grabbed, key, tok, base, fail]() {
            const QImage image = grabbed.convertToFormat(QImage::Format_RGB32);
            const int w = image.width(), h = image.height();
            QJsonObject result{
                {QStringLiteral("token"), tok},
                {QStringLiteral("ok"), true},
                {QStringLiteral("w"), w},
                {QStringLiteral("h"), h},
            };
            bool whole = base.version == 0 || base.image.size() != image.size();
            QJsonArray tiles;
            if (!whole) {
                // Compare square by square, row by row; only changed squares go.
                QVector<QRect> changed;
                int total = 0;
                for (int ty = 0; ty < h; ty += kSnapTile) {
                    const int th = qMin(kSnapTile, h - ty);
                    for (int tx = 0; tx < w; tx += kSnapTile) {
                        const int tw = qMin(kSnapTile, w - tx);
                        ++total;
                        for (int y = ty; y < ty + th; ++y) {
                            const uchar *a = image.constScanLine(y) + tx * 4;
                            const uchar *b = base.image.constScanLine(y) + tx * 4;
                            if (memcmp(a, b, size_t(tw) * 4) != 0) {
                                changed.append(QRect(tx, ty, tw, th));
                                break;
                            }
                        }
                    }
                }
                if (changed.isEmpty()) {
                    // The page has not changed: nothing to send or to draw.
                    result.insert(QStringLiteral("same"), true);
                    result.insert(QStringLiteral("from"), QString::number(base.version));
                    result.insert(QStringLiteral("version"), QString::number(base.version));
                    QMetaObject::invokeMethod(qApp, [key, result]() {
                        emit_view(key, "snapshot",
                                  QString::fromUtf8(QJsonDocument(result).toJson(QJsonDocument::Compact)));
                    }, Qt::QueuedConnection);
                    return;
                }
                if (changed.size() > total * kSnapFullShare) {
                    whole = true;
                } else {
                    for (const QRect &r : changed) {
                        const QString url = snap_jpeg(image.copy(r));
                        if (url.isEmpty()) {
                            whole = true;
                            break;
                        }
                        tiles.append(QJsonObject{
                            {QStringLiteral("x"), r.x()},
                            {QStringLiteral("y"), r.y()},
                            {QStringLiteral("url"), url},
                        });
                    }
                }
            }
            if (whole) {
                const QString url = snap_jpeg(image);
                if (url.isEmpty()) {
                    QMetaObject::invokeMethod(qApp, fail, Qt::QueuedConnection);
                    return;
                }
                result.insert(QStringLiteral("url"), url);
            } else {
                result.insert(QStringLiteral("from"), QString::number(base.version));
                result.insert(QStringLiteral("tiles"), tiles);
            }
            QMetaObject::invokeMethod(qApp, [key, image, result]() mutable {
                // The page may have closed meanwhile: then nothing is kept.
                if (!g_ctx || !g_ctx->children.contains(key)) return;
                SnapBase &next = g_snap_base[key];
                next.image = image;
                next.version = ++g_snap_version;
                result.insert(QStringLiteral("version"), QString::number(next.version));
                emit_view(key, "snapshot",
                          QString::fromUtf8(QJsonDocument(result).toJson(QJsonDocument::Compact)));
            }, Qt::QueuedConnection);
        });
    });
}

// Mirror the app's theme into Qt's own chrome (menus, dialogs) with a palette
// swap. Deliberately *not* via QStyleHints::setColorScheme: on X11 that asks the
// platform theme to re-apply itself, which re-configures platform windows, and Qt
// then dereferences a window that is already gone while handling the native event
// that results — a SIGSEGV in QXcbWindow::handleNativeEvent (reproduced on the
// kiosk's display). A palette touches no window, and the app styles its pages
// itself (the Browser plugin pushes the scheme for browsed pages).
//
// Browsed pages learn the scheme from Blink's `preferredColorScheme`, which is
// what `prefers-color-scheme` reports: a site with a dark style uses it, one
// without stays as its author made it (never Chromium's automatic darkening).
// QtWebEngine 6.8 has no runtime API for it -- QStyleHints::colorScheme and the
// palette are ignored on X11, `settings.forceDarkMode` only inverts colours --
// so it goes in as a Chromium switch before the engine starts. The scheme is
// therefore saved here and applied on the next start of the shell.
// The app theme's tooltip colours (`liteaura_qt_set_tooltip_colors`), kept so a
// later palette swap (`liteaura_qt_set_color_scheme`) does not undo them.
static QColor g_tip_bg, g_tip_fg, g_tip_border;

static void apply_tooltip_colors() {
    if (!g_tip_bg.isValid() || !g_tip_fg.isValid()) return;
    // Page tooltips are WebEngine's QML delegate, a Controls `ToolTip` whose
    // Basic style paints `palette.toolTipBase`/`toolTipText` with a
    // `palette.dark` border; QML palettes inherit the application's. Only the
    // palette changes: no style sheet, which would repolish every widget.
    QPalette palette = QApplication::palette();
    palette.setColor(QPalette::ToolTipBase, g_tip_bg);
    palette.setColor(QPalette::ToolTipText, g_tip_fg);
    if (g_tip_border.isValid()) palette.setColor(QPalette::Dark, g_tip_border);
    QApplication::setPalette(palette);
    // The Controls styles give their items the style theme's palette, not the
    // application's, so the scene's window palette is set too: popups (the
    // tooltip) inherit it from there. `palette` is QQuickWindow's QML
    // property, a QQuickPalette whose colour roles are plain properties.
    if (!g_ctx || !g_ctx->scene || !g_ctx->scene->quickWindow()) return;
    QObject *quick = g_ctx->scene->quickWindow()->property("palette").value<QObject *>();
    if (!quick) return;
    quick->setProperty("toolTipBase", g_tip_bg);
    quick->setProperty("toolTipText", g_tip_fg);
    if (g_tip_border.isValid()) quick->setProperty("dark", g_tip_border);
}

/// Tooltips in the app's theme instead of Qt's stock yellow: every `title` on
/// any page (the app's buttons, a site in the Browser) is a Qt Quick tooltip.
void liteaura_qt_set_tooltip_colors(const char *bg, const char *fg, const char *border) {
    if (!bg || !fg) return;
    const QColor b(QString::fromUtf8(bg));
    const QColor f(QString::fromUtf8(fg));
    if (!b.isValid() || !f.isValid()) return;
    g_tip_bg = b;
    g_tip_fg = f;
    g_tip_border = border ? QColor(QString::fromUtf8(border)) : QColor();
    apply_tooltip_colors();
}

void liteaura_qt_set_color_scheme(const char *scheme) {
    if (!scheme) return;
    const bool dark =
        QString::fromUtf8(scheme).compare(QStringLiteral("dark"), Qt::CaseInsensitive) == 0;
    save_page_color_scheme(dark);
    static int applied = -1; // -1 unset, 0 light, 1 dark
    if (applied == (dark ? 1 : 0)) return;
    applied = dark ? 1 : 0;

    QPalette palette;
    if (dark) {
        palette.setColor(QPalette::Window, QColor(0x1e, 0x1e, 0x1e));
        palette.setColor(QPalette::WindowText, QColor(0xf0, 0xf0, 0xf0));
        palette.setColor(QPalette::Base, QColor(0x27, 0x27, 0x27));
        palette.setColor(QPalette::AlternateBase, QColor(0x1e, 0x1e, 0x1e));
        palette.setColor(QPalette::Text, QColor(0xf0, 0xf0, 0xf0));
        palette.setColor(QPalette::Button, QColor(0x27, 0x27, 0x27));
        palette.setColor(QPalette::ButtonText, QColor(0xf0, 0xf0, 0xf0));
        palette.setColor(QPalette::ToolTipBase, QColor(0x27, 0x27, 0x27));
        palette.setColor(QPalette::ToolTipText, QColor(0xf0, 0xf0, 0xf0));
        palette.setColor(QPalette::Highlight, QColor(0x2f, 0x6f, 0xd0));
        palette.setColor(QPalette::HighlightedText, QColor(0xff, 0xff, 0xff));
        palette.setColor(QPalette::PlaceholderText, QColor(0x9a, 0x9a, 0x9a));
        palette.setColor(QPalette::Disabled, QPalette::Text, QColor(0x8a, 0x8a, 0x8a));
        palette.setColor(QPalette::Disabled, QPalette::WindowText, QColor(0x8a, 0x8a, 0x8a));
    } else {
        palette = QApplication::style()->standardPalette();
    }
    QApplication::setPalette(palette);
    apply_tooltip_colors();
}

void liteaura_qt_view_back(const char *id) {
    if (!g_ctx) return;
    QMetaObject::invokeMethod(g_ctx->scene_root, "pageAction",
                              Q_ARG(QVariant, QString::fromUtf8(id)),
                              Q_ARG(QVariant, QStringLiteral("Back")));
}

void liteaura_qt_view_forward(const char *id) {
    if (!g_ctx) return;
    QMetaObject::invokeMethod(g_ctx->scene_root, "pageAction",
                              Q_ARG(QVariant, QString::fromUtf8(id)),
                              Q_ARG(QVariant, QStringLiteral("Forward")));
}

void liteaura_qt_view_reload(const char *id) {
    if (!g_ctx) return;
    QMetaObject::invokeMethod(g_ctx->scene_root, "pageAction",
                              Q_ARG(QVariant, QString::fromUtf8(id)),
                              Q_ARG(QVariant, QStringLiteral("Reload")));
}

void liteaura_qt_view_focus(const char *id) {
    if (!g_ctx) return;
    if (auto *view = qobject_cast<QQuickItem *>(g_ctx->children.value(QString::fromUtf8(id)))) {
        view->forceActiveFocus();
    }
}

// Paste text into a page: the Clipboard menu picked an entry while a Browser
// page was focused. The text goes onto the system clipboard first (the engine
// pastes from there), then the engine's Paste action runs on the view's focused
// element -- a site's paste handler still wins.
void liteaura_qt_view_paste(const char *id, const char *text) {
    if (!g_ctx) return;
    if (!g_ctx->children.contains(QString::fromUtf8(id))) return;
    if (text) QGuiApplication::clipboard()->setText(QString::fromUtf8(text));
    liteaura_qt_view_focus(id);
    QMetaObject::invokeMethod(g_ctx->scene_root, "pageAction",
                              Q_ARG(QVariant, QString::fromUtf8(id)),
                              Q_ARG(QVariant, QStringLiteral("Paste")));
}

// Run one named engine action on a page view (the app's context menu over a
// page sends Cut / Copy / Paste / SelectAll; navigation keeps its own ops).
// Same shape as the paste op: focus the view, then run the action through the
// engine, so the page's own handlers still win.
void liteaura_qt_view_action(const char *id, const char *verb) {
    if (!g_ctx || !verb) return;
    if (!g_ctx->children.contains(QString::fromUtf8(id))) return;
    liteaura_qt_view_focus(id);
    QMetaObject::invokeMethod(g_ctx->scene_root, "pageAction",
                              Q_ARG(QVariant, QString::fromUtf8(id)),
                              Q_ARG(QVariant, QString::fromUtf8(verb)));
}

// Evaluate a script inside one page view. The QML side runs it and reports the
// result through `pageJsResult`; the app's Browser window uses this for the
// AI's read/click tools.
void liteaura_qt_view_run_js(const char *id, const char *token, const char *script) {
    if (!g_ctx || !id || !token || !script) return;
    if (!g_ctx->children.contains(QString::fromUtf8(id))) return;
    QMetaObject::invokeMethod(g_ctx->scene_root, "pageJs",
                              Q_ARG(QVariant, QString::fromUtf8(id)),
                              Q_ARG(QVariant, QString::fromUtf8(token)),
                              Q_ARG(QVariant, QString::fromUtf8(script)));
}

// Find in a page with the engine's own find. Flags are WebEngineView's
// FindFlags: 1 FindBackward, 2 FindCaseSensitively.
void liteaura_qt_view_find(const char *id, const char *text, int backwards, int case_sensitive) {
    if (!g_ctx || !id) return;
    const QString key = QString::fromUtf8(id);
    if (!g_ctx->children.contains(key)) return;
    const QString query = QString::fromUtf8(text ? text : "");
    if (query.isEmpty()) g_finding.remove(key);
    else g_finding.insert(key);
    const int flags = (backwards ? 1 : 0) | (case_sensitive ? 2 : 0);
    QMetaObject::invokeMethod(g_ctx->scene_root, "pageFind", Q_ARG(QVariant, key),
                              Q_ARG(QVariant, query), Q_ARG(QVariant, flags));
}

void liteaura_qt_view_zoom(const char *id, double factor) {
    if (!g_ctx || !id) return;
    if (QObject *view = g_ctx->children.value(QString::fromUtf8(id))) {
        view->setProperty("userZoom", qBound(0.25, factor, 5.0));
    }
}

namespace {

/// Where a print lands: an absolute path keeps its folder, a bare name goes to
/// the downloads folder; the name is made safe, ends in .pdf and never
/// replaces an existing file.
QString resolve_print_path(const QString &raw) {
    const QFileInfo info(raw.trimmed());
    QString dir;
    if (info.isAbsolute()) {
        dir = info.absolutePath();
    } else {
        dir = g_downloads_dir.isEmpty()
            ? QStandardPaths::writableLocation(QStandardPaths::DownloadLocation)
            : g_downloads_dir;
    }
    QString name = sanitize_download_name(info.fileName().isEmpty() ? QStringLiteral("page")
                                                                     : info.fileName());
    if (!name.endsWith(QStringLiteral(".pdf"), Qt::CaseInsensitive)) name += QStringLiteral(".pdf");
    QDir().mkpath(dir);
    return unique_download_path(dir, name);
}

void emit_print_failed(const QString &id, const QString &path, const QString &error) {
    const QJsonObject result{
        {QStringLiteral("ok"), false},
        {QStringLiteral("path"), path},
        {QStringLiteral("error"), error},
    };
    emit_view(id, "printed", QString::fromUtf8(QJsonDocument(result).toJson(QJsonDocument::Compact)));
}

}  // namespace

void liteaura_qt_view_print(const char *id, const char *path) {
    if (!g_ctx || !id) return;
    const QString key = QString::fromUtf8(id);
    if (!g_ctx->children.contains(key)) {
        emit_print_failed(key, QString(), QStringLiteral("no such view"));
        return;
    }
    if (g_printing.contains(key)) {
        emit_print_failed(key, QString(), QStringLiteral("already printing"));
        return;
    }
    const QString target = resolve_print_path(QString::fromUtf8(path ? path : ""));
    const bool letter = QLocale::system().measurementSystem() == QLocale::ImperialUSSystem;
    const int size_id = static_cast<int>(letter ? QPageSize::Letter : QPageSize::A4);
    QVariant started;
    QMetaObject::invokeMethod(g_ctx->scene_root, "pagePrint", Q_RETURN_ARG(QVariant, started),
                              Q_ARG(QVariant, key), Q_ARG(QVariant, target),
                              Q_ARG(QVariant, size_id));
    if (!started.toBool()) {
        emit_print_failed(key, target, QStringLiteral("could not start printing"));
        return;
    }
    g_printing.insert(key);
}

void liteaura_qt_set_shortcuts(const char *bindings_json) {
    const QJsonDocument doc = QJsonDocument::fromJson(QByteArray(bindings_json ? bindings_json : ""));
    g_shortcuts.clear();
    for (const QJsonValue &value : doc.array()) {
        const QJsonObject entry = value.toObject();
        const QString keys = entry.value(QStringLiteral("keys")).toString();
        const QString action = entry.value(QStringLiteral("action")).toString();
        if (keys.isEmpty() || action.isEmpty()) continue;
        g_shortcuts.insert(keys, ShortcutBinding{
            action, entry.value(QStringLiteral("when")).toString() == QLatin1String("finding")});
    }
}

void liteaura_qt_view_close(const char *id) {
    if (!g_ctx) return;
    const QString key = QString::fromUtf8(id);
    g_finding.remove(key);
    g_page_fullscreen.remove(key);
    g_printing.remove(key);
    g_snap_base.remove(key);
    if (QObject *view = g_ctx->children.take(key)) {
        view->deleteLater();
    }
}

void liteaura_qt_set_filter_cb(liteaura_filter_cb cb, void *userdata) {
    g_filter_cb = cb;
    if (userdata) g_cb_userdata = userdata;
}

void liteaura_qt_set_ua_cb(liteaura_ua_cb cb, void *userdata) {
    g_ua_cb = cb;
    if (userdata) g_cb_userdata = userdata;
}

void liteaura_qt_set_family(liteaura_family_cb cb, int youtube_restrict, const char *doh_template) {
    g_family_cb = cb;
    g_family_youtube = youtube_restrict != 0;
    g_family_doh = doh_template ? QString::fromUtf8(doh_template) : QString();
}

void liteaura_qt_set_download_cb(liteaura_download_cb cb, void *userdata) {
    g_download_cb = cb;
    if (userdata) g_cb_userdata = userdata;
}

void liteaura_qt_set_clipboard_cb(liteaura_clipboard_cb cb, void *userdata) {
    g_clipboard_cb = cb;
    if (userdata) g_cb_userdata = userdata;
}

void liteaura_qt_set_download_dir(const char *dir) { g_downloads_dir = QString::fromUtf8(dir); }

void liteaura_qt_download_action(const char *id, const char *action) {
    const QString key = QString::fromUtf8(id);
    auto download = g_downloads.value(key);
    if (!download) return;
    const QString verb = QString::fromUtf8(action);
    if (verb == QLatin1String("pause")) {
        download->pause();
    } else if (verb == QLatin1String("resume")) {
        download->resume();
    } else if (verb == QLatin1String("cancel")) {
        download->cancel();
    } else if (verb == QLatin1String("forget")) {
        g_downloads.remove(key);
        if (g_download_cb) {
            g_download_cb(g_cb_userdata, id, "removed", "{}");
        }
    }
}


// ── Print HTML to PDF ──────────────────────────────────────────────────────
//
// The app's document editor hands over a complete HTML document; it is
// written to a private temporary directory, loaded in an invisible
// QWebEnginePage (its own off-the-record profile, JavaScript off, no remote
// loads) and printed with Chromium's own print pipeline — the same layout,
// fonts and line breaks the user saw in the editor. The PDF goes back to the
// app view base64-encoded through `window.__liteauraPrinted({id, ok, data|error})`;
// the app uploads it to the server itself, so the server never has to trust a
// file path from the shell.

namespace {

void deliver_printed(const QString &id, bool ok, const QByteArray &pdf, const QString &error) {
    QJsonObject result;
    result.insert(QStringLiteral("id"), id);
    result.insert(QStringLiteral("ok"), ok);
    if (ok) {
        result.insert(QStringLiteral("data"), QString::fromLatin1(pdf.toBase64()));
    } else {
        result.insert(QStringLiteral("error"), error);
    }
    const QString script = QStringLiteral("window.__liteauraPrinted && window.__liteauraPrinted(%1)")
                               .arg(QString::fromUtf8(QJsonDocument(result).toJson(QJsonDocument::Compact)));
    liteaura_qt_main_run_js(script.toUtf8().constData(), 0);
}

void print_html_now(const QString &id, const QString &html, const QJsonObject &options) {
    auto *dir = new QTemporaryDir();
    if (!dir->isValid()) {
        delete dir;
        deliver_printed(id, false, {}, QStringLiteral("no temporary directory"));
        return;
    }
    const QString html_path = dir->filePath(QStringLiteral("document.html"));
    const QString pdf_path = dir->filePath(QStringLiteral("document.pdf"));
    {
        QFile file(html_path);
        if (!file.open(QIODevice::WriteOnly) || file.write(html.toUtf8()) < 0) {
            delete dir;
            deliver_printed(id, false, {}, QStringLiteral("could not write the document"));
            return;
        }
    }

    // Page size and margins (millimetres) from the editor's page setup.
    const QString size_name = options.value(QStringLiteral("size")).toString(QStringLiteral("A4"));
    const QPageSize size(size_name == QLatin1String("Letter") ? QPageSize::Letter : QPageSize::A4);
    const bool landscape = options.value(QStringLiteral("landscape")).toBool(false);
    const QJsonArray m = options.value(QStringLiteral("margins")).toArray();
    auto margin = [&m](int i, double fallback) { return m.size() == 4 ? m.at(i).toDouble(fallback) : fallback; };
    const QMarginsF margins(margin(3, 20), margin(0, 18), margin(1, 20), margin(2, 18));
    const QPageLayout layout(size, landscape ? QPageLayout::Landscape : QPageLayout::Portrait, margins,
                             QPageLayout::Millimeter);

    auto *profile = new QWebEngineProfile();  // off-the-record, nothing persisted
    auto *page = new QWebEnginePage(profile);
    page->settings()->setAttribute(QWebEngineSettings::JavascriptEnabled, false);
    page->settings()->setAttribute(QWebEngineSettings::LocalContentCanAccessRemoteUrls, false);
    page->settings()->setAttribute(QWebEngineSettings::LocalContentCanAccessFileUrls, false);

    auto done = std::make_shared<bool>(false);
    auto finish = [=](bool ok, const QByteArray &pdf, const QString &error) {
        if (*done) return;
        *done = true;
        deliver_printed(id, ok, pdf, error);
        // The profile must outlive its page: release it (and the temporary
        // files) only once the page is really gone.
        QObject::connect(page, &QObject::destroyed, profile, [profile, dir]() {
            profile->deleteLater();
            delete dir;
        });
        page->deleteLater();
    };
    QObject::connect(page, &QWebEnginePage::loadFinished, page, [=](bool ok) {
        if (!ok) {
            finish(false, {}, QStringLiteral("the document did not load"));
            return;
        }
        page->printToPdf(pdf_path, layout);
    });
    QObject::connect(page, &QWebEnginePage::pdfPrintingFinished, page,
                     [=](const QString &path, bool ok) {
                         if (!ok) {
                             finish(false, {}, QStringLiteral("printing failed"));
                             return;
                         }
                         QFile file(path);
                         if (!file.open(QIODevice::ReadOnly)) {
                             finish(false, {}, QStringLiteral("could not read the PDF"));
                             return;
                         }
                         finish(true, file.readAll(), {});
                     });
    // A page that never finishes must not leave the editor waiting forever.
    QTimer::singleShot(60000, page, [=]() { finish(false, {}, QStringLiteral("timed out")); });
    page->load(QUrl::fromLocalFile(html_path));
}

}  // namespace

void liteaura_qt_print_html(const char *id, const char *html, const char *options_json) {
    const QString id_s = QString::fromUtf8(id);
    const QString html_s = QString::fromUtf8(html);
    const QJsonObject options = QJsonDocument::fromJson(QByteArray(options_json)).object();
    // Queued onto the GUI thread, where QtWebEngine objects must live.
    QMetaObject::invokeMethod(
        qApp, [id_s, html_s, options]() { print_html_now(id_s, html_s, options); }, Qt::QueuedConnection);
}

#include "liteaura.moc"
