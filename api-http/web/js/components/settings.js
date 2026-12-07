import { api } from '../api.js';
import {
  normalizeTimelapseConfig,
  validateTimelapseSettings,
} from '../timelapse-settings-helpers.js';

export class SettingsComponent {
  constructor(app) {
    this.app = app;

    this.pollingSecondsInput = document.getElementById('cfg-polling-seconds');
    this.betweenSecondsInput = document.getElementById('cfg-between-seconds');
    this.recordingClipInput = document.getElementById('cfg-recording-clip');
    this.sendErrorsSwitch = document.getElementById('cfg-send-errors');
    this.autoRenewalSwitch = document.getElementById('cfg-auto-renewal');
    this.maxStorageMbInput = document.getElementById('cfg-events-max-storage-mb');
    this.maxAgeDaysInput = document.getElementById('cfg-events-max-age-days');
    this.cleanupModeSelect = document.getElementById('cfg-events-cleanup-mode');
    this.timelapseEnableSwitch = document.getElementById('cfg-timelapse-enable');
    this.timelapseSendSwitch = document.getElementById('cfg-timelapse-send-in-report');
    this.timelapseIntervalInput = document.getElementById('cfg-timelapse-interval-minutes');
    this.timelapseTargetDurationInput = document.getElementById('cfg-timelapse-target-duration');
    this.timelapseRetentionInput = document.getElementById('cfg-timelapse-retention-days');
    this.timelapsePresetButtons = Array.from(document.querySelectorAll('.timelapse-preset-btn'));

    this.initEvents();
  }

  initEvents() {
    // Save Settings button
    document.getElementById('save-general-settings-btn')?.addEventListener('click', () => {
      this.saveSettings();
    });

    // Reset Defaults button
    document.getElementById('reset-config-btn')?.addEventListener('click', () => {
      this.app.confirmAction(
        'Reset Configuration',
        'Are you sure you want to restore all polling and detection settings to their default values?',
        async () => {
          try {
            await api.resetConfig();
            this.app.showToast('Configuration reset to defaults successfully', 'success');
            await this.load();
          } catch (err) {
            this.app.showToast(`Reset failed: ${err.message}`, 'error');
          }
        }
      );
    });

    // Timelapse interval quick presets (15m, 30m, 60m)
    this.timelapsePresetButtons.forEach((btn) => {
      btn.addEventListener('click', () => {
        const val = Number(btn.dataset.interval);
        if (this.timelapseIntervalInput && Number.isFinite(val)) {
          this.timelapseIntervalInput.value = String(val);
          this.timelapseIntervalInput.setAttribute('aria-invalid', 'false');
          this.syncIntervalPresets(val);
        }
      });
    });

    this.timelapseIntervalInput?.addEventListener('input', () => {
      this.timelapseIntervalInput.setAttribute('aria-invalid', 'false');
      const rawInterval = this.timelapseIntervalInput.value.trim();
      this.syncIntervalPresets(rawInterval === '' ? Number.NaN : Number(rawInterval));
    });
    this.timelapseTargetDurationInput?.addEventListener('input', () => {
      this.timelapseTargetDurationInput.setAttribute('aria-invalid', 'false');
    });
    this.timelapseRetentionInput?.addEventListener('input', () => {
      this.timelapseRetentionInput.setAttribute('aria-invalid', 'false');
    });
  }

  syncIntervalPresets(activeMinutes) {
    this.timelapsePresetButtons.forEach((btn) => {
      const presetVal = Number(btn.dataset.interval);
      const isActive = presetVal === activeMinutes;
      btn.setAttribute('aria-pressed', isActive ? 'true' : 'false');
      btn.classList.toggle('active', isActive);
    });
  }

  async load() {
    try {
      const config = await api.getConfig();

      this.pollingSecondsInput.value = config.polling_seconds ?? 5;
      this.betweenSecondsInput.value = config.between_seconds ?? 30;
      this.recordingClipInput.value = config.recording_clip ?? 30;
      this.sendErrorsSwitch.checked = Boolean(config.send_errors);
      this.autoRenewalSwitch.checked = Boolean(config.auto_renewal);

      const eventsCfg = config.events || {};
      if (this.maxStorageMbInput) {
        this.maxStorageMbInput.value = eventsCfg.max_storage_mb ?? 1024;
      }
      if (this.maxAgeDaysInput) {
        this.maxAgeDaysInput.value = eventsCfg.max_age_days ?? 30;
      }
      if (this.cleanupModeSelect) {
        this.cleanupModeSelect.value = eventsCfg.cleanup_mode || 'delete_all';
      }

      const tlCfg = normalizeTimelapseConfig(config.timelapse);
      if (this.timelapseEnableSwitch) {
        this.timelapseEnableSwitch.checked = tlCfg.enable;
      }
      if (this.timelapseSendSwitch) {
        this.timelapseSendSwitch.checked = tlCfg.send_in_daily_report;
      }
      if (this.timelapseIntervalInput) {
        this.timelapseIntervalInput.value = tlCfg.interval_minutes;
        this.timelapseIntervalInput.setAttribute('aria-invalid', 'false');
      }
      if (this.timelapseTargetDurationInput) {
        this.timelapseTargetDurationInput.value = tlCfg.target_duration_per_camera_seconds;
        this.timelapseTargetDurationInput.setAttribute('aria-invalid', 'false');
      }
      if (this.timelapseRetentionInput) {
        this.timelapseRetentionInput.value = tlCfg.retention_days;
        this.timelapseRetentionInput.setAttribute('aria-invalid', 'false');
      }
      this.syncIntervalPresets(tlCfg.interval_minutes);
    } catch (err) {
      console.error('Failed to load general settings:', err);
      this.app.showToast(`Error loading settings: ${err.message}`, 'error');
    }
  }

  async saveSettings() {
    try {
      const pollingConfig = {
        polling_seconds: parseInt(this.pollingSecondsInput.value, 10),
        between_seconds: parseInt(this.betweenSecondsInput.value, 10),
        recording_clip: parseInt(this.recordingClipInput.value, 10),
        send_errors: this.sendErrorsSwitch.checked,
        auto_renewal: this.autoRenewalSwitch.checked,
      };

      const maxStorageMb = parseInt(this.maxStorageMbInput?.value ?? '1024', 10);
      const maxAgeDays = parseInt(this.maxAgeDaysInput?.value ?? '30', 10);
      if (Number.isNaN(maxStorageMb) || maxStorageMb < 0 || Number.isNaN(maxAgeDays) || maxAgeDays < 0) {
        this.app.showToast('Storage limit and max age must be non-negative integers.', 'error');
        return;
      }

      const eventsRetentionConfig = {
        max_storage_mb: maxStorageMb,
        max_age_days: maxAgeDays,
        cleanup_mode: this.cleanupModeSelect?.value || 'delete_all',
      };

      const timelapseValidation = validateTimelapseSettings({
        enable: Boolean(this.timelapseEnableSwitch?.checked),
        send_in_daily_report: Boolean(this.timelapseSendSwitch?.checked),
        interval_minutes: this.timelapseIntervalInput?.value ?? 30,
        target_duration_per_camera_seconds: this.timelapseTargetDurationInput?.value ?? 10,
        retention_days: this.timelapseRetentionInput?.value ?? 7,
      });

      if (!timelapseValidation.valid) {
        const fieldMap = {
          interval_minutes: this.timelapseIntervalInput,
          target_duration_per_camera_seconds: this.timelapseTargetDurationInput,
          retention_days: this.timelapseRetentionInput,
        };
        const badEl = fieldMap[timelapseValidation.field];
        if (badEl) {
          badEl.setAttribute('aria-invalid', 'true');
          badEl.focus();
        }
        this.app.showToast(timelapseValidation.error, 'error');
        return;
      }

      this.app.showToast('Saving general settings...', 'info');
      await Promise.all([
        api.updatePollingConfig(pollingConfig),
        api.updateEventsRetentionConfig(eventsRetentionConfig),
        api.updateTimelapseConfig(timelapseValidation.value),
      ]);
      this.app.showToast('General settings saved successfully!', 'success');
    } catch (err) {
      console.error('Failed to save settings:', err);
      this.app.showToast(`Save error: ${err.message}`, 'error');
    }
  }
}
