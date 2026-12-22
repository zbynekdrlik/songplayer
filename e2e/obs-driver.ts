/**
 * Thin wrapper around obs-websocket-js for PP's cg OBS (`OBS_WS_URL`, :4455),
 * whose program SongPlayer takes there as the NDI input "OBS manuál". The one
 * user is PP's manual-scene check (`post-deploy-pp.spec.ts`): it sets cg
 * OBS's manual scene and puts it back.
 *
 * #410: SongPlayer's own program is cut through its API (`program-cut.ts`).
 * #415: resolume-snv has no OBS any more, and no suite there uses this.
 */

import OBSWebSocket from "obs-websocket-js";
import { waitForPreviewApplied, waitForSceneSwitchApplied } from "./obs-scene-wait";

export class ObsDriver {
  // Cached once per driver (studio mode does not change mid-suite).
  private studioMode: boolean | null = null;

  private constructor(private obs: OBSWebSocket) {}

  static async connect(url: string, password?: string): Promise<ObsDriver> {
    const obs = new OBSWebSocket();
    await obs.connect(url, password);
    return new ObsDriver(obs);
  }

  async currentProgramScene(): Promise<string> {
    const r = await this.obs.call("GetCurrentProgramScene");
    return (r as { currentProgramSceneName: string }).currentProgramSceneName;
  }

  async currentPreviewScene(): Promise<string> {
    const r = await this.obs.call("GetCurrentPreviewScene");
    return (r as { currentPreviewSceneName: string }).currentPreviewSceneName;
  }

  async listScenes(): Promise<string[]> {
    const r = await this.obs.call("GetSceneList");
    // obs-websocket-js types `scenes` as plain JSON objects.
    return (r as unknown as { scenes: { sceneName: string }[] }).scenes.map((s) => s.sceneName);
  }

  private async studioModeEnabled(): Promise<boolean> {
    if (this.studioMode === null) {
      const r = await this.obs.call("GetStudioModeEnabled");
      this.studioMode = (r as { studioModeEnabled: boolean }).studioModeEnabled;
    }
    return this.studioMode;
  }

  /**
   * Switch cg OBS's program scene and wait until the switch has ACTUALLY
   * taken effect (#170).
   *
   *  - A switch to the scene already on program is sent as asked: the
   *    callers guard against it themselves (cg OBS's own same-scene 2 s fade
   *    drops the next switch's event, #170).
   *  - In studio mode, drive the transition the studio way
   *    (`SetCurrentPreviewScene` + `TriggerStudioModeTransition`) so OBS emits
   *    the program-scene-changed event SongPlayer reacts to; fall back to
   *    `SetCurrentProgramScene` when studio mode is off.
   *  - Wait until the program scene equals the target AND the transition has
   *    ENDED (a name-only read is satisfied mid-fade), then a short settle so
   *    SongPlayer processes the post-transition event (its reaction is <1ms).
   */
  async switchScene(sceneName: string): Promise<void> {
    // Track the transition so we can wait for it to END, not just for the
    // program-scene name to flip (which happens mid-fade). Subscribe BEFORE
    // triggering so the Started event is never missed.
    let transitionActive = false;
    const onStart = () => {
      transitionActive = true;
    };
    const onEnd = () => {
      transitionActive = false;
    };
    this.obs.on("SceneTransitionStarted", onStart);
    this.obs.on("SceneTransitionEnded", onEnd);

    try {
      if (await this.studioModeEnabled()) {
        await this.obs.call("SetCurrentPreviewScene", { sceneName });
        // The preview change is applied asynchronously — trigger only once OBS
        // reports it, else the transition fades the program scene to itself.
        await waitForPreviewApplied(() => this.currentPreviewScene(), sceneName);
        // We KNOW a transition is about to run — mark it active BEFORE the
        // trigger, so the settle check cannot fire before the
        // SceneTransitionStarted frame arrives. GetCurrentProgramScene can
        // report the target near the transition's start, so relying on the
        // async Started event would reinstate the round-2 name-only early
        // return. Only the real SceneTransitionEnded frame clears it. Set
        // BEFORE the call, never after: a Cut ends at once, and its Ended
        // frame may be handled before the call's promise continuation runs,
        // which a flag raised after the call would undo.
        transitionActive = true;
        await this.obs.call("TriggerStudioModeTransition");
      } else {
        await this.obs.call("SetCurrentProgramScene", { sceneName });
      }
      await waitForSceneSwitchApplied(
        () => this.currentProgramScene(),
        () => transitionActive,
        sceneName,
      );
    } finally {
      this.obs.off("SceneTransitionStarted", onStart);
      this.obs.off("SceneTransitionEnded", onEnd);
    }

    await new Promise((r) => setTimeout(r, 400));
  }

  async disconnect(): Promise<void> {
    try {
      await this.obs.disconnect();
    } catch {
      // Ignore errors during disconnect.
    }
  }
}
