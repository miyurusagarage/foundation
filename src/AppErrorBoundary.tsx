import { Component, type ErrorInfo, type ReactNode } from "react";

export interface AppErrorBoundaryProps {
  children: ReactNode;
}

interface AppErrorBoundaryState {
  error?: Error;
}

export class AppErrorBoundary extends Component<AppErrorBoundaryProps, AppErrorBoundaryState> {
  state: AppErrorBoundaryState = {};

  static getDerivedStateFromError(error: Error): AppErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("Foundation interface error", error, info.componentStack);
  }

  render() {
    if (!this.state.error) return this.props.children;

    return (
      <main className="fatalErrorScreen" role="alert">
        <section>
          <span aria-hidden="true">!</span>
          <p>Foundation</p>
          <h1>The interface stopped unexpectedly.</h1>
          <p>{this.state.error.message || "An unexpected interface error occurred."}</p>
          <small>Your local data was not reset or deleted.</small>
          <button type="button" onClick={() => window.location.reload()}>Reload Foundation</button>
        </section>
      </main>
    );
  }
}
