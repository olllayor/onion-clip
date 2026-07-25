import { Component, type ErrorInfo, type ReactNode } from "react";

interface ErrorBoundaryProps {
  children: ReactNode;
}

interface ErrorBoundaryState {
  error: Error | null;
}

/**
 * Catches render-time exceptions anywhere below it (e.g. untrusted IPC
 * payloads with an unexpected shape) so a single bad response renders a
 * readable fallback instead of unmounting the whole tree to a white screen.
 */
export default class ErrorBoundary extends Component<
  ErrorBoundaryProps,
  ErrorBoundaryState
> {
  state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("Onion Clip crashed:", error, info.componentStack);
  }

  private reset = () => {
    this.setState({ error: null });
  };

  render() {
    const { error } = this.state;
    if (!error) {
      return this.props.children;
    }

    return (
      <div className="url-input-container error-boundary">
        <h2>Something went wrong</h2>
        <p className="status-message selectable">{error.message}</p>
        <button type="button" className="primary-button" onClick={this.reset}>
          Reset
        </button>
      </div>
    );
  }
}
