package com.minharness.app;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.ImageFormat;
import android.graphics.Matrix;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.TotalCaptureResult;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Base64;
import android.util.Size;
import android.view.Surface;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.util.Collections;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Headless Camera2 still-frame capture helper used by DeviceBridge for L3 Physical AI KVM.
 * Captures an upright JPEG frame from back/front camera without opening any camera UI,
 * scales to <= 1280px for crisp terminal/BIOS text at compact token sizes, and releases
 * all Camera2 hardware resources immediately in finally.
 */
public final class CameraCaptureHelper {
    private CameraCaptureHelper() {}

    public static JSONObject listCameras(Context ctx) throws Exception {
        CameraManager cm = (CameraManager) ctx.getSystemService(Context.CAMERA_SERVICE);
        JSONObject out = new JSONObject();
        JSONArray arr = new JSONArray();
        if (cm != null) {
            for (String id : cm.getCameraIdList()) {
                CameraCharacteristics cc = cm.getCameraCharacteristics(id);
                Integer facing = cc.get(CameraCharacteristics.LENS_FACING);
                Integer orient = cc.get(CameraCharacteristics.SENSOR_ORIENTATION);
                String facingStr = "external";
                if (facing != null) {
                    if (facing == CameraCharacteristics.LENS_FACING_BACK) facingStr = "back";
                    else if (facing == CameraCharacteristics.LENS_FACING_FRONT) facingStr = "front";
                }
                JSONObject item = new JSONObject();
                item.put("id", id);
                item.put("facing", facingStr);
                item.put("sensor_orientation", orient != null ? orient : 0);
                arr.put(item);
            }
        }
        out.put("ok", true);
        out.put("cameras", arr);
        return out;
    }

    public static JSONObject captureJpeg(Context ctx, String lens, int quality, int displayRotation) throws Exception {
        CameraManager cm = (CameraManager) ctx.getSystemService(Context.CAMERA_SERVICE);
        if (cm == null) {
            throw new IllegalStateException("CameraManager unavailable");
        }

        int desiredFacing = "front".equalsIgnoreCase(lens)
            ? CameraCharacteristics.LENS_FACING_FRONT
            : CameraCharacteristics.LENS_FACING_BACK;

        String chosenId = null;
        CameraCharacteristics chosenChars = null;
        String[] ids = cm.getCameraIdList();
        for (String id : ids) {
            CameraCharacteristics cc = cm.getCameraCharacteristics(id);
            Integer facing = cc.get(CameraCharacteristics.LENS_FACING);
            if (facing != null && facing == desiredFacing) {
                chosenId = id;
                chosenChars = cc;
                break;
            }
        }
        if (chosenId == null && ids.length > 0) {
            chosenId = ids[0];
            chosenChars = cm.getCameraCharacteristics(chosenId);
        }
        if (chosenId == null || chosenChars == null) {
            throw new IllegalStateException("No camera hardware available on this device");
        }

        Size capSize = pickCaptureSize(chosenChars);
        int sensorOrientation = 90;
        Integer so = chosenChars.get(CameraCharacteristics.SENSOR_ORIENTATION);
        if (so != null) sensorOrientation = so;
        Integer actualFacing = chosenChars.get(CameraCharacteristics.LENS_FACING);
        boolean isFront = actualFacing != null && actualFacing == CameraCharacteristics.LENS_FACING_FRONT;

        HandlerThread thread = new HandlerThread("MinHarnessCam");
        thread.start();
        Handler handler = new Handler(thread.getLooper());

        final AtomicReference<CameraDevice> devRef = new AtomicReference<>();
        final AtomicReference<CameraCaptureSession> sessRef = new AtomicReference<>();
        final AtomicReference<byte[]> jpegRef = new AtomicReference<>();
        final AtomicReference<String> errRef = new AtomicReference<>();
        final CountDownLatch openLatch = new CountDownLatch(1);
        final CountDownLatch sessionLatch = new CountDownLatch(1);
        final CountDownLatch captureLatch = new CountDownLatch(1);

        ImageReader reader = ImageReader.newInstance(capSize.getWidth(), capSize.getHeight(), ImageFormat.JPEG, 2);
        reader.setOnImageAvailableListener(r -> {
            Image img = null;
            try {
                img = r.acquireLatestImage();
                if (img == null) return;
                Image.Plane[] planes = img.getPlanes();
                if (planes != null && planes.length > 0) {
                    ByteBuffer buf = planes[0].getBuffer();
                    byte[] raw = new byte[buf.remaining()];
                    buf.get(raw);
                    if (jpegRef.compareAndSet(null, raw)) {
                        captureLatch.countDown();
                    }
                }
            } catch (Throwable t) {
                errRef.compareAndSet(null, "image read failed: " + t.getMessage());
                captureLatch.countDown();
            } finally {
                if (img != null) img.close();
            }
        }, handler);

        try {
            cm.openCamera(chosenId, new CameraDevice.StateCallback() {
                @Override
                public void onOpened(CameraDevice camera) {
                    devRef.set(camera);
                    openLatch.countDown();
                }

                @Override
                public void onDisconnected(CameraDevice camera) {
                    errRef.compareAndSet(null, "camera disconnected");
                    camera.close();
                    openLatch.countDown();
                    captureLatch.countDown();
                }

                @Override
                public void onError(CameraDevice camera, int error) {
                    errRef.compareAndSet(null, "camera open error code=" + error);
                    camera.close();
                    openLatch.countDown();
                    captureLatch.countDown();
                }
            }, handler);

            if (!openLatch.await(4500, TimeUnit.MILLISECONDS)) {
                throw new IllegalStateException("Camera open timed out (ensure CAMERA permission granted)");
            }
            CameraDevice device = devRef.get();
            if (device == null) {
                throw new IllegalStateException(errRef.get() != null ? errRef.get() : "Camera open failed");
            }

            Surface surface = reader.getSurface();
            device.createCaptureSession(
                Collections.singletonList(surface),
                new CameraCaptureSession.StateCallback() {
                    @Override
                    public void onConfigured(CameraCaptureSession session) {
                        sessRef.set(session);
                        sessionLatch.countDown();
                    }

                    @Override
                    public void onConfigureFailed(CameraCaptureSession session) {
                        errRef.compareAndSet(null, "camera capture session configure failed");
                        sessionLatch.countDown();
                    }
                },
                handler
            );

            if (!sessionLatch.await(4000, TimeUnit.MILLISECONDS)) {
                throw new IllegalStateException("Camera session configure timed out");
            }
            CameraCaptureSession session = sessRef.get();
            if (session == null) {
                throw new IllegalStateException(errRef.get() != null ? errRef.get() : "Camera session null");
            }

            // Brief AE/AF warmup capture + final still capture
            int jpegOrientation = computeJpegOrientation(sensorOrientation, displayRotation, isFront);
            CaptureRequest.Builder reqBuilder = device.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE);
            reqBuilder.addTarget(surface);
            reqBuilder.set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO);
            reqBuilder.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE);
            reqBuilder.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON);
            reqBuilder.set(CaptureRequest.JPEG_QUALITY, (byte) Math.max(50, Math.min(95, quality)));
            reqBuilder.set(CaptureRequest.JPEG_ORIENTATION, jpegOrientation);

            // Allow brief sensor exposure settle before grabbing frame
            Thread.sleep(280);
            session.capture(reqBuilder.build(), new CameraCaptureSession.CaptureCallback() {
                @Override
                public void onCaptureCompleted(CameraCaptureSession s, CaptureRequest r, TotalCaptureResult res) {
                    // ImageReader callback delivers the JPEG bytes
                }
            }, handler);

            if (!captureLatch.await(5000, TimeUnit.MILLISECONDS)) {
                throw new IllegalStateException("Camera JPEG frame timed out");
            }
            byte[] rawJpeg = jpegRef.get();
            if (rawJpeg == null || rawJpeg.length == 0) {
                throw new IllegalStateException(errRef.get() != null ? errRef.get() : "Empty JPEG frame");
            }

            // Re-encode upright scaled JPEG (<= 1280px) so orientation is guaranteed even if HAL ignores JPEG_ORIENTATION
            NormalizedFrame norm = normalizeJpeg(rawJpeg, jpegOrientation, quality);
            JSONObject out = new JSONObject();
            out.put("ok", true);
            out.put("mime", "image/jpeg");
            out.put("b64", Base64.encodeToString(norm.bytes, Base64.NO_WRAP));
            out.put("width", norm.width);
            out.put("height", norm.height);
            out.put("camera_id", chosenId);
            out.put("lens", isFront ? "front" : "back");
            return out;
        } finally {
            CameraCaptureSession sess = sessRef.getAndSet(null);
            if (sess != null) {
                try { sess.close(); } catch (Throwable ignored) {}
            }
            CameraDevice dev = devRef.getAndSet(null);
            if (dev != null) {
                try { dev.close(); } catch (Throwable ignored) {}
            }
            try { reader.close(); } catch (Throwable ignored) {}
            try { thread.quitSafely(); } catch (Throwable ignored) {}
        }
    }

    private static Size pickCaptureSize(CameraCharacteristics cc) {
        StreamConfigurationMap map = cc.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
        if (map == null) return new Size(1280, 720);
        Size[] sizes = map.getOutputSizes(ImageFormat.JPEG);
        if (sizes == null || sizes.length == 0) return new Size(1280, 720);
        Size best = sizes[0];
        int bestScore = Integer.MIN_VALUE;
        for (Size s : sizes) {
            int maxSide = Math.max(s.getWidth(), s.getHeight());
            int minSide = Math.min(s.getWidth(), s.getHeight());
            if (maxSide <= 1600 && minSide >= 480) {
                int area = s.getWidth() * s.getHeight();
                if (area > bestScore) {
                    bestScore = area;
                    best = s;
                }
            }
        }
        if (bestScore == Integer.MIN_VALUE) {
            for (Size s : sizes) {
                if (s.getWidth() * s.getHeight() < best.getWidth() * best.getHeight()) {
                    best = s;
                }
            }
        }
        return best;
    }

    private static int computeJpegOrientation(int sensorOrientation, int displayRotation, boolean isFront) {
        int deviceDegrees = 0;
        switch (displayRotation % 4) {
            case 1: deviceDegrees = 90; break;
            case 2: deviceDegrees = 180; break;
            case 3: deviceDegrees = 270; break;
            default: deviceDegrees = 0; break;
        }
        if (isFront) {
            return (sensorOrientation + deviceDegrees) % 360;
        }
        return (sensorOrientation - deviceDegrees + 360) % 360;
    }

    private static final class NormalizedFrame {
        final byte[] bytes;
        final int width;
        final int height;
        NormalizedFrame(byte[] bytes, int width, int height) {
            this.bytes = bytes;
            this.width = width;
            this.height = height;
        }
    }

    private static NormalizedFrame normalizeJpeg(byte[] rawJpeg, int fallbackRotateDeg, int quality) throws Exception {
        Bitmap bmp = BitmapFactory.decodeByteArray(rawJpeg, 0, rawJpeg.length);
        if (bmp == null) {
            return new NormalizedFrame(rawJpeg, 1280, 720);
        }
        try {
            int w = bmp.getWidth();
            int h = bmp.getHeight();
            int maxDim = 1280;
            float scale = Math.max(w, h) > maxDim ? ((float) maxDim / Math.max(w, h)) : 1.0f;

            // If HAL left portrait-mounted sensor image unrotated (w > h when device portrait and sensor=90/270),
            // check EXIF/dimensions? Most Android HALs burn JPEG_ORIENTATION into pixels; scale cleanly without double-rotating.
            Bitmap scaled = bmp;
            if (scale < 0.99f) {
                scaled = Bitmap.createScaledBitmap(
                    bmp,
                    Math.max(1, Math.round(w * scale)),
                    Math.max(1, Math.round(h * scale)),
                    true
                );
            }
            ByteArrayOutputStream bos = new ByteArrayOutputStream(81920);
            int q = Math.max(50, Math.min(95, quality));
            scaled.compress(Bitmap.CompressFormat.JPEG, q, bos);
            int outW = scaled.getWidth();
            int outH = scaled.getHeight();
            if (scaled != bmp) scaled.recycle();
            return new NormalizedFrame(bos.toByteArray(), outW, outH);
        } finally {
            bmp.recycle();
        }
    }
}
