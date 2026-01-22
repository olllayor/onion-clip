Since we are building a **native macOS app with Rust**, the generic Python pipeline is too slow and heavy for us. We have a massive advantage: direct access to Apple's Silicon (Metal/CoreML) and the OS-level Vision frameworks.

Here is the updated **"Secret Sauce" Pipeline** specifically optimized for **Rust + macOS**.

### 1. The High-Level Rust/Mac Architecture

Instead of sending video to the cloud (expensive/slow), we process locally.

**Input (Local File)**  **Metal-Accelerated Whisper (Rust)**  **LLM Analysis (API)**  **Apple Vision Framework (Swift Bridge)**  **FFmpeg Render**

---

### 2. The Detailed Pipeline Steps

#### Step A: Ingestion (Done)

* **Tool:** `yt-dlp` (Called via `std::process::Command`).
* **Key:** Ensure we download the best video *and* audio, then merge them. `yt-dlp -f "bestvideo+bestaudio/best" --merge-output-format mp4`.

#### Step B: The "High-Fidelity" Transcription (Local)

* **The Problem:** We cannot use `yt-dlp` transcripts for pro-level captions. They lack word-level precision.
* **The Rust Solution:** Use **`whisper-rs`**.
* This binds to `whisper.cpp`, which runs on the **Apple Neural Engine/GPU** via Metal. It is blazing fast on M1/M2/M3 chips.
* **Output:** A struct containing `start_time`, `end_time`, and `text` for **every single word**.
* *Why this matters:* This data is the coordinate system for our animations later.



#### Step C: The "Editor Brain" (LLM)

* **The Workflow:**
1. Convert our detailed Whisper transcript into a simple text block with timestamp markers every ~30 seconds.
2. Send this text to an LLM (Claude 3.5 Sonnet or GPT-4o) using `reqwest`.
3. **The Prompt:** Ask for JSON output containing: `start_time`, `end_time`, `virality_score`, and `reason`.


* **Optimization:** Do not send the video. Only send text. It’s cheap and fast.

#### Step D: The "Cinematographer" (Dynamic Cropping)

*This is the hardest part to engineer in a native app.*

**1. Face Detection (The Apple Way)**
Don't use OpenCV (it's bloated). Use Apple's **Vision Framework** (`VNSequenceRequestHandler`).

* **Implementation:** We likely need a tiny **Swift** file bridged to our Rust app (or use the `objc` crate, though Swift is easier for Vision).
* **Process:**
* Extract 1 frame every 0.5 seconds from the *selected clip segment* using FFmpeg.
* Pass frames to Vision to get `boundingBox` of the face.



**2. The Smoothing Algorithm (Crucial)**

* **Raw Data:** Face coordinates will be jittery. If the user moves their head slightly, the raw crop will shake.
* **The Secret:** Implement a **Low-Pass Filter** or **Moving Average** in Rust.
* *Logic:* "Current Camera Position = (Previous Position * 0.9) + (New Face Position * 0.1)".
* This makes the camera "glide" smoothly to follow the speaker, rather than snapping instantly.



#### Step E: The "VFX Artist" (Rendering)

We need to generate the video with the vertical crop *and* the fancy captions in one pass.

**1. The `.ass` File Generation**
Write a Rust function that converts our Word-Level Timestamps (from Step B) into an **Advanced Substation Alpha (.ass)** file.

* **Header:** Define styles (Font: Montserrat-Bold, PrimaryColour: &H00FFFFFF, Outline: 2).
* **Events:**
* *Standard:* `Dialogue: 0,0:00:01.20,0:00:01.50,Default,,0,0,0,,word`
* *Highlighted:* `Dialogue: 0,0:00:01.20,0:00:01.50,Highlight,,0,0,0,,{\c&H00FF00&}word`
* *Animation:* Use `.ass` tags like `{\t}` to animate size (pop-in effect).



**2. The FFmpeg Command**
Your Rust app constructs this single, complex command:

```bash
ffmpeg -i input.mp4 \
-vf "ass=captions.ass, crop=w=1080:h=1920:x='if(gte(t,prev_time), new_x, old_x)':y=..." \
-c:a copy output_short.mp4

```

*(Note: Real dynamic cropping in FFmpeg usually requires generating a "sendcmd" file or complex filter expressions based on the smoothed coordinates you calculated in Step D).*

---

### 3. Summary of the "Secret Sauce"

| Feature | The Generic Way | The **Rust/macOS Pro Way** |
| --- | --- | --- |
| **Transcription** | Cloud API (Slow/Costly) | **Local `whisper-rs` (Metal accelerated)** |
| **Face Detect** | Python + OpenCV | **Native Apple Vision Framework** |
| **Camera Work** | Static Center Crop | **Smoothed "Glide" Algorithm** |
| **Captions** | Burn-in standard text | **Procedural `.ass` generation (Karaoke style)** |
| **Speed** | 1x Real-time | **10x Real-time (Hardware encoding)** |

### Interactive Next Step

The most complex logic here is usually the **Camera Smoothing** (taking raw face coordinates and turning them into smooth `x,y` crop values for FFmpeg).
