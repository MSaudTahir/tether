package io.github.msaudtahir.tether.buddy;

import android.app.Notification;
import android.app.PendingIntent;
import android.app.RemoteInput;
import android.content.ComponentName;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.media.MediaMetadata;
import android.media.session.MediaController;
import android.media.session.MediaSessionManager;
import android.media.session.PlaybackState;
import android.net.Uri;
import android.os.Binder;
import android.os.Build;
import android.os.Bundle;
import android.os.Process;
import android.os.SystemClock;
import android.service.notification.NotificationListenerService;
import android.service.notification.StatusBarNotification;
import android.util.Base64;

import java.io.ByteArrayOutputStream;
import java.util.List;

/**
 * Tether's way in, called by its on-device helper (running as adb's shell):
 *   "intent" (notification key)        → { "intent": the notification's content PendingIntent }
 *   "actions"                          → { "keys": [...], "titles<i>": [...], "inputs<i>": [...] }
 *   "action" ("key\nindex\nbase64 text") runs a notification's action, with a reply if it takes one
 *   "dismiss" (notification key)       → clears it
 *   "media"                            → the playing (or last active) media session, with its art
 *   "media_control" ("toggle", "play", "pause", "next", "previous" or "seek:<ms>")
 */
public final class Provider extends ContentProvider {
    private static final int SHELL_UID = 2000;

    @Override
    public Bundle call(String method, String arg, Bundle extras) {
        int caller = Binder.getCallingUid();
        if (caller != SHELL_UID && caller != Process.ROOT_UID) {
            throw new SecurityException("Only adb can use Tether Buddy");
        }
        Bundle result = new Bundle();
        result.putInt("version", 3);
        long identity = Binder.clearCallingIdentity();
        try {
            // Media only needs the listener to be allowed, not connected.
            if ("media".equals(method)) {
                media(getContext(), result);
                return result;
            }
            if ("media_control".equals(method)) {
                result.putBoolean("ok", control(getContext(), arg));
                return result;
            }
            Listener listener = connectedListener();
            result.putBoolean("listening", listener != null);
            if (listener == null) {
                return result;
            }
            switch (method) {
                case "intent":
                    StatusBarNotification sbn = find(listener, arg);
                    if (sbn != null) {
                        result.putParcelable("intent", sbn.getNotification().contentIntent);
                    }
                    break;
                case "actions":
                    actions(listener, result);
                    break;
                case "action":
                    result.putBoolean("ok", runAction(listener, arg));
                    break;
                case "dismiss":
                    listener.cancelNotification(arg);
                    result.putBoolean("ok", true);
                    break;
                default:
                    break;
            }
        } catch (Exception e) {
            result.putString("error", e.toString());
        } finally {
            Binder.restoreCallingIdentity(identity);
        }
        return result;
    }

    /**
     * The notification listener, once Android has connected it. Android doesn't always (after an
     * update, or when the phone stopped Buddy): then ask it to, and wait a moment.
     */
    private Listener connectedListener() {
        Listener listener = Listener.connected;
        if (listener != null || Build.VERSION.SDK_INT < 24) {
            return listener;
        }
        NotificationListenerService.requestRebind(new ComponentName(getContext(), Listener.class));
        for (int i = 0; i < 30 && Listener.connected == null; i++) {
            SystemClock.sleep(100);
        }
        return Listener.connected;
    }

    private static StatusBarNotification find(Listener listener, String key) {
        for (StatusBarNotification sbn : listener.getActiveNotifications()) {
            if (sbn.getKey().equals(key)) {
                return sbn;
            }
        }
        return null;
    }

    private static void actions(Listener listener, Bundle result) {
        StatusBarNotification[] active = listener.getActiveNotifications();
        String[] keys = new String[active.length];
        for (int i = 0; i < active.length; i++) {
            keys[i] = active[i].getKey();
            Notification.Action[] actions = active[i].getNotification().actions;
            int count = actions == null ? 0 : actions.length;
            String[] titles = new String[count];
            boolean[] inputs = new boolean[count];
            for (int a = 0; a < count; a++) {
                titles[a] = actions[a].title == null ? "" : actions[a].title.toString();
                RemoteInput[] remote = actions[a].getRemoteInputs();
                inputs[a] = remote != null && remote.length > 0;
            }
            result.putStringArray("titles" + i, titles);
            result.putBooleanArray("inputs" + i, inputs);
        }
        result.putStringArray("keys", keys);
    }

    private boolean runAction(Listener listener, String arg) throws Exception {
        String[] parts = arg.split("\n", -1);
        StatusBarNotification sbn = find(listener, parts[0]);
        if (sbn == null || parts.length < 2) {
            return false;
        }
        Notification.Action[] actions = sbn.getNotification().actions;
        int index = Integer.parseInt(parts[1]);
        if (actions == null || index < 0 || index >= actions.length) {
            return false;
        }
        Notification.Action action = actions[index];
        Intent fill = new Intent();
        RemoteInput[] remote = action.getRemoteInputs();
        if (remote != null && remote.length > 0 && parts.length > 2) {
            String text = new String(Base64.decode(parts[2], Base64.DEFAULT), "UTF-8");
            Bundle answers = new Bundle();
            for (RemoteInput input : remote) {
                answers.putCharSequence(input.getResultKey(), text);
            }
            RemoteInput.addResultsToIntent(remote, fill, answers);
        }
        action.actionIntent.send(listener, 0, fill);
        return true;
    }

    private static MediaController session(Context context) {
        MediaSessionManager manager = (MediaSessionManager) context.getSystemService(Context.MEDIA_SESSION_SERVICE);
        List<MediaController> sessions = manager.getActiveSessions(new ComponentName(context, Listener.class));
        MediaController best = null;
        for (MediaController controller : sessions) {
            PlaybackState state = controller.getPlaybackState();
            if (state != null && state.getState() == PlaybackState.STATE_PLAYING) {
                return controller;
            }
            if (best == null && controller.getMetadata() != null) {
                best = controller;
            }
        }
        return best;
    }

    private static void media(Context context, Bundle result) {
        MediaController controller = session(context);
        if (controller == null) {
            return;
        }
        result.putString("package", controller.getPackageName());
        MediaMetadata meta = controller.getMetadata();
        if (meta != null) {
            result.putString("title", text(meta, MediaMetadata.METADATA_KEY_TITLE));
            result.putString("artist", text(meta, MediaMetadata.METADATA_KEY_ARTIST));
            result.putString("album", text(meta, MediaMetadata.METADATA_KEY_ALBUM));
            result.putLong("duration", meta.getLong(MediaMetadata.METADATA_KEY_DURATION));
            Bitmap art = meta.getBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART);
            if (art == null) {
                art = meta.getBitmap(MediaMetadata.METADATA_KEY_ART);
            }
            if (art != null) {
                int side = Math.max(art.getWidth(), art.getHeight());
                if (side > 320) {
                    art = Bitmap.createScaledBitmap(art, art.getWidth() * 320 / side, art.getHeight() * 320 / side, true);
                }
                ByteArrayOutputStream png = new ByteArrayOutputStream();
                art.compress(Bitmap.CompressFormat.PNG, 100, png);
                result.putByteArray("art", png.toByteArray());
            }
        }
        PlaybackState state = controller.getPlaybackState();
        if (state != null) {
            result.putInt("state", state.getState());
            long position = state.getPosition();
            if (state.getState() == PlaybackState.STATE_PLAYING) {
                position += (long) ((SystemClock.elapsedRealtime() - state.getLastPositionUpdateTime()) * state.getPlaybackSpeed());
            }
            result.putLong("position", Math.max(0, position));
        }
    }

    private static String text(MediaMetadata meta, String key) {
        CharSequence value = meta.getText(key);
        return value == null ? "" : value.toString();
    }

    private static boolean control(Context context, String arg) {
        MediaController controller = session(context);
        if (controller == null) {
            return false;
        }
        MediaController.TransportControls controls = controller.getTransportControls();
        PlaybackState state = controller.getPlaybackState();
        boolean playing = state != null && state.getState() == PlaybackState.STATE_PLAYING;
        if (arg.startsWith("seek:")) {
            controls.seekTo(Long.parseLong(arg.substring(5)));
            return true;
        }
        switch (arg) {
            case "toggle":
                if (playing) controls.pause(); else controls.play();
                return true;
            case "play": controls.play(); return true;
            case "pause": controls.pause(); return true;
            case "next": controls.skipToNext(); return true;
            case "previous": controls.skipToPrevious(); return true;
            default: return false;
        }
    }

    @Override public boolean onCreate() { return true; }
    @Override public Cursor query(Uri uri, String[] p, String s, String[] a, String o) { return null; }
    @Override public String getType(Uri uri) { return null; }
    @Override public Uri insert(Uri uri, ContentValues values) { return null; }
    @Override public int delete(Uri uri, String s, String[] a) { return 0; }
    @Override public int update(Uri uri, ContentValues v, String s, String[] a) { return 0; }
}
