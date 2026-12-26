package com.minharness.app;

import android.Manifest;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.widget.EditText;
import android.widget.TextView;
import android.widget.Toast;
import java.util.ArrayList;

/**
 * Push-to-talk {@link SpeechRecognizer} controller for {@link FloatingControlService}.
 */
final class OverlayVoiceController {
    interface Callbacks {
        EditText getTaskInput();
        void onTextUpdated();
    }

    private final Context ctx;
    private final Handler mainHandler;
    private final Callbacks callbacks;
    private SpeechRecognizer speechRecognizer;
    private TextView voiceMicChip;
    private boolean voiceListening = false;

    OverlayVoiceController(Context ctx, Handler mainHandler, Callbacks callbacks) {
        this.ctx = ctx;
        this.mainHandler = mainHandler;
        this.callbacks = callbacks;
    }

    void bindChip(TextView chip) {
        this.voiceMicChip = chip;
        refreshVoiceChipUi();
    }

    void startVoiceHold() {
        mainHandler.post(() -> {
            if (ctx.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                Toast.makeText(ctx, "请先授予麦克风权限", Toast.LENGTH_SHORT).show();
                Intent i = new Intent(ctx, MainActivity.class);
                i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
                i.putExtra(MainActivity.EXTRA_REQUEST_AUDIO_PERM, true);
                ctx.startActivity(i);
                return;
            }
            if (!SpeechRecognizer.isRecognitionAvailable(ctx)) {
                Toast.makeText(ctx, "当前系统未安装本地语音识别服务", Toast.LENGTH_SHORT).show();
                return;
            }
            try {
                if (speechRecognizer == null) {
                    speechRecognizer = SpeechRecognizer.createSpeechRecognizer(ctx);
                    speechRecognizer.setRecognitionListener(new RecognitionListener() {
                        @Override public void onReadyForSpeech(Bundle params) {}
                        @Override public void onBeginningOfSpeech() {}
                        @Override public void onRmsChanged(float rmsdB) {}
                        @Override public void onBufferReceived(byte[] buffer) {}
                        @Override public void onEndOfSpeech() {}
                        @Override
                        public void onError(int error) {
                            voiceListening = false;
                            refreshVoiceChipUi();
                        }
                        @Override
                        public void onResults(Bundle results) {
                            voiceListening = false;
                            refreshVoiceChipUi();
                            applyVoiceMatches(results);
                        }
                        @Override
                        public void onPartialResults(Bundle partialResults) {
                            applyVoiceMatches(partialResults);
                        }
                        @Override public void onEvent(int eventType, Bundle params) {}
                    });
                }
                Intent recog = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
                recog.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
                recog.putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true);
                recog.putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1);
                voiceListening = true;
                refreshVoiceChipUi();
                speechRecognizer.startListening(recog);
            } catch (Exception e) {
                voiceListening = false;
                refreshVoiceChipUi();
                Toast.makeText(ctx, "语音识别启动失败: " + e.getMessage(), Toast.LENGTH_SHORT).show();
            }
        });
    }

    void stopVoiceHold() {
        mainHandler.post(() -> {
            voiceListening = false;
            refreshVoiceChipUi();
            if (speechRecognizer != null) {
                try {
                    speechRecognizer.stopListening();
                } catch (Exception ignored) {
                }
            }
        });
    }

    private void applyVoiceMatches(Bundle b) {
        EditText taskInput = callbacks.getTaskInput();
        if (b == null || taskInput == null) return;
        ArrayList<String> list = b.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        if (list != null && !list.isEmpty()) {
            String best = list.get(0);
            if (best != null && !best.trim().isEmpty()) {
                taskInput.setText(best.trim());
                if (taskInput.getText() != null) {
                    taskInput.setSelection(taskInput.getText().length());
                }
                callbacks.onTextUpdated();
            }
        }
    }

    private void refreshVoiceChipUi() {
        if (voiceMicChip == null) return;
        voiceMicChip.setText(voiceListening ? "🎙️ 松开识别…" : "🎤 按住说话");
        voiceMicChip.setTextColor(voiceListening ? Theme.BRAND : Theme.TEXT_SOFT);
        voiceMicChip.setBackground(Theme.rounded(
            ctx,
            voiceListening ? Theme.GREEN_BG : Theme.SURFACE_2,
            voiceListening ? Theme.BRAND : 0,
            99
        ));
    }

    void destroyVoiceRecognizerOnMain() {
        Runnable r = () -> {
            if (speechRecognizer != null) {
                try {
                    speechRecognizer.cancel();
                    speechRecognizer.destroy();
                } catch (Exception ignored) {
                }
                speechRecognizer = null;
            }
        };
        if (Looper.myLooper() == Looper.getMainLooper()) {
            r.run();
        } else {
            mainHandler.post(r);
        }
    }
}
