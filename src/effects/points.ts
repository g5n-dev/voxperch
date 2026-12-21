import { rgb } from "./water";
interface Renderer {
  paint(data: Float32Array, n: number, color: string): void;
  dispose(): void;
}
function gpu(canvas: HTMLCanvasElement, gl: WebGLRenderingContext): Renderer {
  function compile(type: number, src: string) {
    const shader = gl.createShader(type)!;
    gl.shaderSource(shader, src);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error("Unsupported point shader");
    return shader;
  }
  const v = compile(
    gl.VERTEX_SHADER,
    `
    attribute vec4 particle;
    varying mediump float brightness;
    void main(){
      gl_Position=vec4(particle.xy,0.,1.);
      gl_PointSize=particle.z*2.65;
      brightness=particle.w;
    }`,
  );
  const f = compile(
    gl.FRAGMENT_SHADER,
    `
    precision mediump float;
    varying mediump float brightness;
    uniform vec3 tint;
    void main(){
      vec2 v=gl_PointCoord-.5;
      float r=dot(v,v);
      float core=1.-smoothstep(.002,.029,r);
      float halo=exp(-r*21.)*.18;
      float power=abs(brightness);
      float a=(core+halo)*power;
      vec3 accent=brightness<0.?mix(tint,tint.gbr,.24):tint;
      vec3 c=mix(accent*accent,accent,min(1.,power*1.3));
      c=mix(c,vec3(1.),clamp((power-.72)*core*.8,0.,.76));
      gl_FragColor=vec4(c*a,a);
    }`,
  );
  const program = gl.createProgram()!;
  gl.attachShader(program, v);
  gl.attachShader(program, f);
  gl.linkProgram(program);
  gl.deleteShader(v);
  gl.deleteShader(f);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error("Unsupported particle program");
  gl.useProgram(program);
  const buffer = gl.createBuffer()!;
  const tint = gl.getUniformLocation(program, "tint");
  const location = gl.getAttribLocation(program, "particle");
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  gl.vertexAttribPointer(location, 4, gl.FLOAT, false, 0, 0);
  gl.enableVertexAttribArray(location);
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.ONE, gl.ONE);
  return {
    paint(data, n, color) {
      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.clear(gl.COLOR_BUFFER_BIT);
      const [r, g, b] = rgb(color);
      gl.uniform3f(tint, r / 255, g / 255, b / 255);
      gl.bufferData(gl.ARRAY_BUFFER, data.subarray(0, n * 4), gl.DYNAMIC_DRAW);
      gl.drawArrays(gl.POINTS, 0, n);
    },
    dispose() {
      gl.deleteBuffer(buffer);
      gl.deleteProgram(program);
    },
  };
}

export function pointRenderer(canvas: HTMLCanvasElement, software = false): Renderer | undefined {
  const gl =
    !software &&
    canvas.getContext("webgl", {
      alpha: true,
      antialias: false,
      depth: false,
      powerPreference: "low-power",
      preserveDrawingBuffer: true,
    });
  if (gl) return gpu(canvas, gl);
  const context = canvas.getContext("2d");
  if (!context) return;
  return {
    paint(points, n, color) {
      const w = canvas.width / 2,
        h = canvas.height / 2;
      context.clearRect(0, 0, w * 2, h * 2);
      const [r, g, b] = rgb(color);
      const secondary =
        "rgb(" +
        [r * 0.76 + g * 0.24, g * 0.76 + b * 0.24, b * 0.76 + r * 0.24].map(Math.round).join(",") +
        ")";
      let alt = false;
      context.fillStyle = color;
      context.globalCompositeOperation = "lighter";
      for (let i = 0; i < n * 4; i += 4) {
        const radius = points[i + 2] * 0.285;
        const tint = points[i + 3] < 0;
        if (tint !== alt) {
          alt = tint;
          context.fillStyle = tint ? secondary : color;
        }
        context.globalAlpha = Math.min(1, Math.abs(points[i + 3]));
        context.fillRect(
          w * (1 + points[i]) - radius,
          h * (1 - points[i + 1]) - radius,
          2 * radius,
          2 * radius,
        );
      }
    },
    dispose() {},
  };
}
